// x86Sim: services on demand on a retail device (core retail/later.rs). launchd starts this as root when an app's
// libsimshim (simshim_later.c) asks for the service com.x86sim.later: it has launchd enable and load the jobs of the
// feature the app needs, which the boot had on launchd's list of disabled services. The firmware has no launchctl; these
// are the two requests launchctl makes for "enable" and "bootstrap".
#include <dispatch/dispatch.h>
#include <errno.h>
#include <mach/mach.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>
#include <xpc/xpc.h>

// (the iOS SDK has these two for macOS only)
extern xpc_connection_t make_service(const char* name, dispatch_queue_t q, uint64_t flags) __asm__("_xpc_connection_create_mach_service");
extern pid_t pid_of(xpc_connection_t c) __asm__("_xpc_connection_get_pid");
enum { kListener = 1 };

typedef struct _xpc_pipe_s* xpc_pipe_t;
extern xpc_pipe_t xpc_pipe_create_from_port(mach_port_t port, uint32_t flags);
extern int xpc_pipe_routine(xpc_pipe_t pipe, xpc_object_t request, xpc_object_t* reply);

enum { kLoad = 800, kEnable = 808 };

// launchd's domains: iOS has nearly all its services in the mobile user's, a few in the system's
static const struct { uint64_t type, handle; } g_domains[] = {{2, 501}, {1, 0}};

static int64_t ask(uint64_t routine, int domain, xpc_object_t m)
{
	static xpc_pipe_t pipe;
	xpc_object_t reply = NULL;
	if (!pipe)
		pipe = xpc_pipe_create_from_port(bootstrap_port, 0);
	xpc_dictionary_set_uint64(m, "subsystem", routine >> 8);
	xpc_dictionary_set_uint64(m, "routine", routine);
	xpc_dictionary_set_uint64(m, "type", g_domains[domain].type);
	xpc_dictionary_set_uint64(m, "handle", g_domains[domain].handle);
	const int e = pipe ? xpc_pipe_routine(pipe, m, &reply) : EINVAL;
	return e ? -e : xpc_dictionary_get_int64(reply, routine == kLoad ? "bootstrap-error" : "error");
}

static int64_t start(const char* label, int domain)
{
	char path[1024];
	xpc_object_t names = xpc_array_create(NULL, 0), paths = xpc_array_create(NULL, 0);
	xpc_array_set_string(names, XPC_ARRAY_APPEND, label);
	xpc_object_t m = xpc_dictionary_create(NULL, NULL, 0);
	xpc_dictionary_set_string(m, "name", label);
	xpc_dictionary_set_value(m, "names", names);
	ask(kEnable, domain, m);
	snprintf(path, sizeof path, "/System/Library/LaunchDaemons/%s.plist", label);
	xpc_array_set_string(paths, XPC_ARRAY_APPEND, path);
	m = xpc_dictionary_create(NULL, NULL, 0);
	xpc_dictionary_set_value(m, "paths", paths);
	xpc_dictionary_set_bool(m, "by-cli", true);
	return ask(kLoad, domain, m);
}

#define DIR_ "/private/var/x86sim/later"

// The feature's jobs, by the boot's list; "loaded-<feature>" tells the apps after this one
static void load(const char* feature, const char* service, pid_t app)
{
	char line[256], want[96], path[256];
	char bad[256] = "";
	int n = 0;
	if (!feature || !service || strspn(feature, "abcdefghijklmnopqrstuvwxyz") != strlen(feature) || snprintf(path, sizeof path, "%s/loaded-%s", DIR_, feature) >= (int) sizeof path)
		return;
	FILE* f = access(path, F_OK) ? fopen(DIR_ "/services", "re") : NULL;
	if (!f)
		return;
	const uint64_t t = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
	const size_t k = (size_t) snprintf(want, sizeof want, "J %s ", feature);
	while (fgets(line, sizeof line, f)) {
		line[strcspn(line, "\n")] = 0;
		if (!strncmp(line, want, k) && ++n && start(line + k, 0) && start(line + k, 1)) {
			strlcat(bad, " ", sizeof bad);
			strlcat(bad, line + k, sizeof bad);
		}
	}
	fclose(f);
	if (!n)
		return;
	if ((f = fopen(path, "we")))
		fclose(f);
	if ((f = fopen(DIR_ "/log", "ae"))) {
		fprintf(f, "%ld %s: pid %d asked for %s: %d jobs in %llu ms", (long) time(NULL), feature, app, service, n, (clock_gettime_nsec_np(CLOCK_UPTIME_RAW) - t) / 1000000);
		fprintf(f, "%s%s\n", *bad ? ", not loaded:" : "", bad);
		fclose(f);
	}
}

int main(void)
{
	dispatch_queue_t q = dispatch_queue_create("com.x86sim.later", NULL);   // one request at a time
	xpc_connection_t l = make_service("com.x86sim.later", q, kListener);
	xpc_connection_set_event_handler(l, ^(xpc_object_t c) {
		if (xpc_get_type(c) != XPC_TYPE_CONNECTION)
			return;
		xpc_connection_set_target_queue(c, q);
		xpc_connection_set_event_handler(c, ^(xpc_object_t m) {
			if (xpc_get_type(m) != XPC_TYPE_DICTIONARY)
				return;
			load(xpc_dictionary_get_string(m, "feature"), xpc_dictionary_get_string(m, "service"), pid_of(c));
			xpc_object_t r = xpc_dictionary_create_reply(m);
			if (r)
				xpc_connection_send_message(c, r);
			alarm(5);   // no process once nobody asks: launchd starts it again for the next one
		});
		xpc_connection_resume(c);
	});
	xpc_connection_resume(l);
	alarm(5);
	dispatch_main();
}
