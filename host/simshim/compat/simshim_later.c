// x86Sim: services on demand. A boot leaves the jobs of the features only some apps need (features-def.json "auto") out
// of launchd, in <device>/LaunchDaemons-later, with a list of their Mach services (core later.rs writes both). An app
// that asks for one of these services gets the feature's jobs loaded first, here, and then its connection as ever.
// Apple's daemons and SpringBoard ask for them at every boot too, without anybody using them: for those they are not
// there, as with the feature switched off. Once loaded a job stays until the next boot (idle, jetsam ends its process).
#include <TargetConditionals.h>
#if TARGET_OS_IOS   // the only kind of simulator with features on auto
#include "simshim_real.h"
#include <dispatch/dispatch.h>
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <mach/mach.h>
#include <mach-o/dyld.h>
#include <spawn.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/file.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

extern char** environ;
typedef struct _xpc_connection_s* xpc_connection_t;
typedef struct xpc_session_s* xpc_session_t;
typedef struct _xpc_rich_error_s* xpc_rich_error_t;
extern xpc_connection_t xpc_connection_create_mach_service(const char* name, dispatch_queue_t q, uint64_t flags);
extern xpc_session_t xpc_session_create_mach_service(const char* name, dispatch_queue_t q, uint64_t flags, xpc_rich_error_t* err);
extern kern_return_t bootstrap_look_up(mach_port_t bp, const char* name, mach_port_t* port);
extern kern_return_t bootstrap_look_up2(mach_port_t bp, const char* name, mach_port_t* port, pid_t pid, uint64_t flags);

static char g_dir[PATH_MAX];   // <device>/LaunchDaemons-later
static char* g_list;           // its "services" file: "S <service> <feature>" and "J <feature> <label>" lines; NULL: nothing to do

// The user's apps, tests and extensions (outside the runtime) and the runtime's own apps, but for its UI services that
// are always up and its extensions (at every boot Wallet's and Screen Time's widgets ask, shown or not)
static bool asks_for_a_user(void)
{
	static const char* const shell[] = {"InputUI", "PosterBoard", "WidgetRenderer_Default", "WidgetRenderer_Activities", "Spotlight"};
	char exe[PATH_MAX]; uint32_t n = sizeof exe;
	const char* root = getenv("SIMULATOR_ROOT");
	if (!root || _NSGetExecutablePath(exe, &n))
		return false;
	for (unsigned i = 0; i < sizeof shell / sizeof *shell; i++)
		if (!strcmp(getprogname(), shell[i]))
			return false;
	return strncmp(exe, root, strlen(root)) || (strstr(exe + strlen(root), "/Applications/") && !strstr(exe, ".appex/"));
}

static void later_read(void* unused)
{
	const char* data = getenv("SIMULATOR_SHARED_RESOURCES_DIRECTORY");
	char p[PATH_MAX]; struct stat st; int fd;
	(void) unused;
	if (!data || !asks_for_a_user())
		return;
	snprintf(g_dir, sizeof g_dir, "%s/../LaunchDaemons-later", data);
	snprintf(p, sizeof p, "%s/services", g_dir);
	if ((fd = open(p, O_RDONLY | O_CLOEXEC)) < 0)
		return;
	char* b = !fstat(fd, &st) ? calloc(1, (size_t) st.st_size + 1) : NULL;
	if (b && read(fd, b, (size_t) st.st_size) == st.st_size)
		g_list = b;
	else
		free(b);
	close(fd);
}

// Loads the feature's jobs that are still there, all with one launchctl, one process at a time
static void later_load(const char* service, const char* feature)
{
	enum { kMax = 32 };
	char lock[PATH_MAX], tool[PATH_MAX], line[160], *argv[kMax + 3] = {tool, "load"};
	int n = 2, fd, status = -1; pid_t pid;
	snprintf(lock, sizeof lock, "%s/lock", g_dir);
	if ((fd = open(lock, O_CREAT | O_RDWR | O_CLOEXEC, 0666)) < 0)
		return;
	while (flock(fd, LOCK_EX) && errno == EINTR) ;
	const size_t k = (size_t) snprintf(line, sizeof line, "\nJ %s ", feature);
	for (const char* at = g_list; n < kMax + 2 && (at = strstr(at, line)); at += k) {
		char from[PATH_MAX], to[PATH_MAX]; const int l = (int) strcspn(at + k, "\n");
		snprintf(from, sizeof from, "%s/%.*s.plist", g_dir, l, at + k);
		snprintf(to, sizeof to, "%s/../LaunchDaemons/%.*s.plist", g_dir, l, at + k);
		if (!rename(from, to))   // not there: loaded already, with a feature that has it too
			argv[n++] = strdup(to);
	}
	if (n > 2) {
		const uint64_t t = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
		snprintf(tool, sizeof tool, "%s/bin/launchctl", getenv("SIMULATOR_ROOT"));
		const int e = posix_spawn(&pid, tool, NULL, NULL, argv, environ);
		if (!e)
			while (waitpid(pid, &status, 0) < 0 && errno == EINTR) ;
		snprintf(lock, sizeof lock, "%s/log", g_dir);
		FILE* out = fopen(lock, "ae");
		if (out) {
			fprintf(out, "%ld %s: %s asked for %s: %d jobs in %llu ms%s\n", (long) time(NULL), feature, getprogname(), service, n - 2,
			        (clock_gettime_nsec_np(CLOCK_UPTIME_RAW) - t) / 1000000, e || status ? " (launchctl failed)" : "");
			fclose(out);
		}
	}
	while (n > 2)
		free(argv[--n]);
	close(fd);
}

static void later_need(const char* service)
{
	static dispatch_once_t once;
	char line[256], feature[64] = "";
	dispatch_once_f(&once, NULL, later_read);
	if (!g_list || !service)
		return;
	const int k = snprintf(line, sizeof line, "\nS %s ", service);
	const char* at = k < (int) sizeof line ? strstr(g_list, line) : NULL;
	if (at && sscanf(at + k, "%63[^\n]", feature) == 1)
		later_load(service, feature);
}

static xpc_connection_t shim_later_connection(const char* name, dispatch_queue_t q, uint64_t flags)
{
	if (!(flags & 1 /* XPC_CONNECTION_MACH_SERVICE_LISTENER */))
		later_need(name);
	return SHIM_REAL(xpc_connection_create_mach_service)(name, q, flags);
}
DYLD_INTERPOSE(shim_later_connection, xpc_connection_create_mach_service)

static xpc_session_t shim_later_session(const char* name, dispatch_queue_t q, uint64_t flags, xpc_rich_error_t* err)
{
	later_need(name);
	return SHIM_REAL(xpc_session_create_mach_service)(name, q, flags, err);
}
DYLD_INTERPOSE(shim_later_session, xpc_session_create_mach_service)

static kern_return_t shim_later_look_up(mach_port_t bp, const char* name, mach_port_t* port)
{
	later_need(name);
	return SHIM_REAL(bootstrap_look_up)(bp, name, port);
}
DYLD_INTERPOSE(shim_later_look_up, bootstrap_look_up)

static kern_return_t shim_later_look_up2(mach_port_t bp, const char* name, mach_port_t* port, pid_t pid, uint64_t flags)
{
	later_need(name);
	return SHIM_REAL(bootstrap_look_up2)(bp, name, port, pid, flags);
}
DYLD_INTERPOSE(shim_later_look_up2, bootstrap_look_up2)
#endif
