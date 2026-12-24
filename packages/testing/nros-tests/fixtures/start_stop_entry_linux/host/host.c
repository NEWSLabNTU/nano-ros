/* GitHub #7640 fixture — the foreign host process of a start/stop image.
 *
 * It owns `main`, the way ArduPilot SITL does, links `libss_entry.a` and only
 * calls the two exports. It never spins: nano-ros runs its own sched-task
 * threads. Between start and stop it measures each thread's voluntary context
 * switches over a window (the D2 wake count, RFC-0113) and reads each thread's
 * scheduling policy and real-time priority, and prints them as
 *
 *   host: thread tid=<n> name=`<comm>` policy=<n> prio=<n> wakes=<n> window_ms=<n>
 *
 * Then it stops the image and lists the threads still alive, so a test can
 * see that stop joined every thread the image started.
 *
 *   host [window_seconds]
 */
#define _GNU_SOURCE
#include <dirent.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

int nros_app_start(void);
void nros_app_stop(void);

#define MAX_THREADS 64

struct thread_row {
    long tid;
    char name[32];
    long wakes;
    int policy;
    int prio;
};

static int read_file(const char *path, char *buf, size_t len) {
    FILE *f = fopen(path, "r");
    if (f == NULL) {
        return -1;
    }
    size_t n = fread(buf, 1, len - 1, f);
    fclose(f);
    buf[n] = '\0';
    return 0;
}

/* Every thread of this process: name, voluntary switches, policy, rt prio. */
static int snapshot(struct thread_row *rows) {
    DIR *d = opendir("/proc/self/task");
    if (d == NULL) {
        return 0;
    }
    int n = 0;
    struct dirent *e;
    while ((e = readdir(d)) != NULL && n < MAX_THREADS) {
        if (e->d_name[0] < '0' || e->d_name[0] > '9') {
            continue;
        }
        struct thread_row *r = &rows[n];
        memset(r, 0, sizeof(*r));
        r->tid = strtol(e->d_name, NULL, 10);
        char path[320];
        char buf[4096];
        snprintf(path, sizeof(path), "/proc/self/task/%s/status", e->d_name);
        if (read_file(path, buf, sizeof(buf)) != 0) {
            continue;
        }
        char *p = strstr(buf, "Name:\t");
        if (p != NULL) {
            sscanf(p + 6, "%31[^\n]", r->name);
        }
        p = strstr(buf, "voluntary_ctxt_switches:\t");
        if (p != NULL && (p == buf || p[-1] == '\n')) {
            r->wakes = strtol(p + strlen("voluntary_ctxt_switches:\t"), NULL, 10);
        }
        snprintf(path, sizeof(path), "/proc/self/task/%s/stat", e->d_name);
        if (read_file(path, buf, sizeof(buf)) == 0) {
            /* Fields counted after the LAST ')': the first one is field 3;
             * rt_priority is field 40, policy field 41. */
            char *q = strrchr(buf, ')');
            int field = 2;
            for (char *tok = q ? strtok(q + 1, " ") : NULL; tok != NULL;
                 tok = strtok(NULL, " ")) {
                field++;
                if (field == 40) {
                    r->prio = atoi(tok);
                } else if (field == 41) {
                    r->policy = atoi(tok);
                    break;
                }
            }
        }
        n++;
    }
    closedir(d);
    return n;
}

static void sleep_ms(long ms) {
    struct timespec ts = {ms / 1000, (ms % 1000) * 1000000L};
    while (nanosleep(&ts, &ts) != 0) {
    }
}

int main(int argc, char **argv) {
    long window_ms = (argc > 1 ? atol(argv[1]) : 5) * 1000;
    setvbuf(stdout, NULL, _IOLBF, 0);

    int rc = nros_app_start();
    printf("host: nros_app_start -> %d\n", rc);
    if (rc != 0) {
        return 1;
    }
    /* The session's first exchanges and discovery happen here, outside the
     * window. */
    sleep_ms(2000);

    static struct thread_row before[MAX_THREADS];
    static struct thread_row after[MAX_THREADS];
    int nb = snapshot(before);
    sleep_ms(window_ms);
    int na = snapshot(after);
    for (int i = 0; i < na; i++) {
        for (int j = 0; j < nb; j++) {
            if (after[i].tid == before[j].tid) {
                printf("host: thread tid=%ld name=`%s` policy=%d prio=%d wakes=%ld window_ms=%ld\n",
                       after[i].tid, after[i].name, after[i].policy, after[i].prio,
                       after[i].wakes - before[j].wakes, window_ms);
            }
        }
    }

    nros_app_stop();
    printf("host: nros_app_stop returned\n");
    /* A stopped image is not running: a second stop is a no-op, and this
     * process does not start a second session. */
    nros_app_stop();
    printf("host: second nros_app_start -> %d\n", nros_app_start());

    int left = snapshot(after);
    printf("host: threads after stop=%d\n", left);
    for (int i = 0; i < left; i++) {
        printf("host: alive after stop name=`%s`\n", after[i].name);
    }
    return 0;
}
