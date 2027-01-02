// x86Sim: one string for each font file. In a simulator libGSFont puts the runtime's path before the path of each font name it knows
// (_FixFontPathsForSimulator; on a device the paths stay constants): 5,400 new strings of 250 characters for 270 files, 1.4 MB in every program
// with a user interface. Here a path that was joined before is the same string again.
#include "simshim_enter.h"
#include <CoreFoundation/CoreFoundation.h>
#include <dlfcn.h>
#include <objc/runtime.h>
#include <pthread.h>
#include <stdbool.h>
#include <stdio.h>

static CFStringRef (*g_join)(CFAllocatorRef, CFArrayRef, CFStringRef);

static bool from_gsfont(const void* caller)
{
	static const void* site;   // (one call in all of libGSFont)
	const void* known = __atomic_load_n(&site, __ATOMIC_RELAXED);
	if (known)
		return caller == known;
	static const char name[] = "/libGSFont.dylib";
	Dl_info in;
	size_t n;
	if (!dladdr(caller, &in) || !in.dli_fname || (n = strlen(in.dli_fname)) < sizeof name || strcmp(in.dli_fname + n + 1 - sizeof name, name))
		return false;
	__atomic_store_n(&site, caller, __ATOMIC_RELAXED);
	return true;
}

static CFStringRef shim_join(CFAllocatorRef allocator, CFArrayRef parts, CFStringRef between)
{
	if (!from_gsfont(__builtin_return_address(0)) || CFArrayGetCount(parts) != 2 || CFStringGetLength(between))
		return g_join(allocator, parts, between);
	static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;
	static CFStringRef root;
	static CFMutableDictionaryRef joined;   // path -> root and path
	CFStringRef first = CFArrayGetValueAtIndex(parts, 0), path = CFArrayGetValueAtIndex(parts, 1);
	pthread_mutex_lock(&lock);
	if (!root || !CFEqual(root, first)) {
		if (root) {
			CFRelease(root);
			CFRelease(joined);
		}
		root = CFRetain(first);
		joined = CFDictionaryCreateMutable(NULL, 0, &kCFTypeDictionaryKeyCallBacks, &kCFTypeDictionaryValueCallBacks);
	}
	CFStringRef s = CFDictionaryGetValue(joined, path);
	if (s)
		CFRetain(s);
	else if ((s = g_join(allocator, parts, between)))
		CFDictionarySetValue(joined, path, s);
	pthread_mutex_unlock(&lock);
	return s;
}

__attribute__((constructor)) static void shim_fonts_init(void)   // before the program has other threads
{
	if (objc_getClass("UIApplication") && !shim_enter((void*) &CFStringCreateByCombiningStrings, (void*) &shim_join, (void**) &g_join))
		fprintf(stderr, "simshim: CFStringCreateByCombiningStrings cannot be entered: each font name has its own path\n");
}
