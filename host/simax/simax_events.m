// x86Sim: what came and went on screen (`x86sim events`, core events.rs): screens, alerts, the keyboard, notification
// banners, and messages that go by themselves (toasts), which a look at the screen a second later misses.
//
// Each is a line of JSON appended to <socket dir>/x86sim-ax-<udid>-events.jsonl, one file for all of a phone's processes: it is
// there when the app has crashed or is suspended, and reading it asks no app anything.
#include <TargetConditionals.h>
#if TARGET_OS_WATCH
#include <AvailabilityInternal.h>
#undef __API_UNAVAILABLE_PLATFORM_watchos
#define __API_UNAVAILABLE_PLATFORM_watchos watchos,introduced=2.0
#endif
#import <UIKit/UIKit.h>
#include <fcntl.h>
#include <objc/message.h>
#include <objc/runtime.h>
#include <sys/stat.h>
#include <sys/time.h>
#include <unistd.h>
#include "simax.h"

static char g_file[260];

static void note(NSString* kind, NSDictionary* more) {
	NSMutableDictionary* m = [more mutableCopy];
	struct timeval tv;
	gettimeofday(&tv, NULL);
	m[@"kind"] = kind;
	m[@"ts"] = @(tv.tv_sec + tv.tv_usec / 1e6);
	m[@"app"] = NSBundle.mainBundle.bundleIdentifier ?: @(getprogname());
	m[@"pid"] = @(getpid());
	NSMutableData* d = [[NSJSONSerialization dataWithJSONObject:m options:0 error:nil] mutableCopy];
	if (!d) return;
	[d appendBytes:"\n" length:1];
	// one write per line: O_APPEND keeps the lines of several processes whole
	int fd = open(g_file, O_WRONLY | O_CREAT | O_APPEND, 0644);
	if (fd < 0) return;
	struct stat st;
	// the last half megabyte or so is kept beside it (events.rs reads both)
	if (fstat(fd, &st) == 0 && st.st_size > 512 * 1024) {
		char old[270];
		snprintf(old, sizeof(old), "%s.1", g_file);
		rename(g_file, old);
	}
	(void)!write(fd, d.bytes, d.length);
	close(fd);
}

// After UIKit's own -[cls sel], `after`
static void hook(Class cls, SEL sel, void (^after)(id self, id arg)) {
	Method m = class_getInstanceMethod(cls, sel);
	if (!m) return;
	void (*was)(id, SEL, uintptr_t) = (void*)method_getImplementation(m);
	method_setImplementation(m, imp_implementationWithBlock(^(id self, uintptr_t arg) {
		was(self, sel, arg);
		@try {
			after(self, sel == @selector(didAddSubview:) ? (__bridge id)(void*)arg : nil);
		} @catch (id ex) {
		}
	}));
}

static NSString* title_of(UIViewController* vc) {
	return s_(kv(kv(vc, @"navigationItem"), @"title")) ?: s_(vc.title);
}

static BOOL container(UIViewController* vc) {
	return isa_(vc, @"UINavigationController") || isa_(vc, @"UITabBarController") || isa_(vc, @"UISplitViewController") || isa_(vc, @"UIPageViewController");
}

static BOOL springboard(void) {
	static int is = -1;
	if (is < 0) is = [NSBundle.mainBundle.bundleIdentifier isEqualToString:@"com.apple.springboard"];
	return is;
}

static void appeared(UIViewController* vc, BOOL now) {
	NSMutableDictionary* m = [NSMutableDictionary dictionary];
	if (isa_(vc, @"UIAlertController")) {
		m[@"title"] = s_(vc.title);
		m[@"text"] = s_(kv(vc, @"message"));
		if (now) {
			NSMutableArray* b = [NSMutableArray array];
			for (id a in kv(vc, @"actions")) [b addObject:s_(kv(a, @"title")) ?: @""];
			m[@"buttons"] = b;
		} else {
			m[@"gone"] = @YES;
		}
		note(@"alert", m);
		return;
	}
	if (!now) return;
	if (isa_(vc, @"NCNotificationShortLookViewController")) {
		id c = kv(kv(vc, @"notificationRequest"), @"content");
		m[@"title"] = s_(kv(c, @"title")) ?: s_(kv(c, @"header"));
		m[@"text"] = s_(kv(c, @"message"));
		m[@"from"] = s_(kv(kv(vc, @"notificationRequest"), @"sectionIdentifier"));
		note(@"banner", m);
		return;
	}
	// a screen of an app: what a container shows, not the container, nor a part of another's view
	if (springboard() || container(vc) || (vc.parentViewController && !container(vc.parentViewController))) return;
	NSString* win = NSStringFromClass([vc.viewIfLoaded.window class]);
	NSString* cls = NSStringFromClass([vc class]);
	// not the keyboard's and the text selection's windows, UIKit's private helpers
	if (!win || [win hasPrefix:@"UITextEffects"] || [win hasPrefix:@"UIRemoteKeyboard"] || [cls hasPrefix:@"UIInput"] || ([cls hasPrefix:@"_"] && ![cls hasPrefix:@"_Tt"])) return;
	m[@"title"] = title_of(vc);
	// Apple's untitled ones are the parts its system programs are made of
	if (!m[@"title"] && [NSBundle.mainBundle.bundleIdentifier hasPrefix:@"com.apple."]) return;
	if ([cls containsString:@"HostingController"]) {
		// SwiftUI's: its class name is the view's whole type; one around a navigation or tab view is no page itself
		if (!m[@"title"] && vc.childViewControllers.count) return;
		cls = @"SwiftUI";
	}
	m[@"class"] = cls;
	if (vc.presentingViewController) m[@"sheet"] = @YES;
	note(@"screen", m);
}

// The text a view shows, its parts' in order
static void texts(UIView* v, NSMutableArray* out, int depth) {
	if (v.hidden || v.alpha < 0.05 || out.count >= 8 || depth > 8) return;
	NSString* t = isa_(v, @"UILabel") || isa_(v, @"UITextView") ? s_(kv(v, @"text")) : s_(v.accessibilityLabel);
	if (t) { [out addObject:t]; return; }
	for (UIView* s in v.subviews) texts(s, out, depth + 1);
}

static BOOL shows(UIView* v) { return v.window && !v.hidden && v.alpha >= 0.05; }
static BOOL active(void) { return UIApplication.sharedApplication.applicationState == UIApplicationStateActive; }

// Small views put over the app's page or window (`to`): a toast when one goes again within 15 s while what is under it
// stays and the app is in front (a page closed takes its bars along, a suspended app's clock stands). One look at all of
// them every quarter second, while there are any.
@interface SimaxOver : NSObject
@property(weak, nonatomic) UIView *v, *to;
@property(strong, nonatomic) NSString* text;
@property(nonatomic) double since;
@property(nonatomic) BOOL sure;
@end
@implementation SimaxOver
@end

static NSMutableArray<SimaxOver*>* g_over;

// Fading or sliding in or out, itself or the one view in it
static BOOL moving(UIView* v) {
	for (int i = 0; v && i < 4; i++, v = v.subviews.count == 1 ? v.subviews[0] : nil)
		if (v.alpha < 0.99 || !CGAffineTransformIsIdentity(v.transform)) return YES;
	return NO;
}

// React Native's pages are views in views, no page controller's own: a toast there is the top one in a view as large as
// the page. Lines that come and go with the page's state ("Loading") are made the same way, but do not fade or slide.
static BOOL react_page(UIView* to, UIView* v) {
	CGSize s = to.bounds.size, all = to.window.bounds.size;
	return [NSStringFromClass([to class]) hasPrefix:@"RCT"] && to.subviews.lastObject == v && s.width >= all.width * 0.9 && s.height >= all.height * 0.7 && s.height <= all.height;
}

static void look(void) {
	double now = CACurrentMediaTime();
	BOOL front = active();
	for (SimaxOver* o in [g_over copy]) {
		UIView *v = o.v, *to = o.to;
		if (v && !o.sure) o.sure = moving(v);
		BOOL stays = front && now - o.since < 15 && to && shows(to);
		if (stays && v && shows(v)) {
			if (o.text) continue;
			// (its text may come after the view)
			NSMutableArray* a = [NSMutableArray array];
			texts(v, a, 0);
			if (a.count) o.text = [a componentsJoinedByString:@" "];
			continue;
		}
		if (stays && o.text && o.sure) note(@"toast", @{ @"text": o.text, @"ms": @(round((now - o.since) * 1000)) });
		[g_over removeObject:o];
	}
	if (g_over.count) dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 250 * NSEC_PER_MSEC), dispatch_get_main_queue(), ^{ look(); });
}

static void added(UIView* to, UIView* v) {
	if (!to.window) return;
	BOOL page = isa_(to, @"UIWindow") || [to.nextResponder isKindOfClass:[UIViewController class]];
	if (!page && !react_page(to, v)) return;
	CGSize s = v.bounds.size, all = to.window.bounds.size;
	// laid out later: looked at anyway; a whole page put in is no toast. UIKit's own (transitions, bars) neither
	if (s.width * s.height > all.width * all.height / 2 || [NSStringFromClass([v class]) hasPrefix:@"_UI"] || [NSStringFromClass([v class]) hasPrefix:@"UI"]) {
		if (![v isMemberOfClass:[UIView class]] && !isa_(v, @"UILabel") && !isa_(v, @"UIVisualEffectView") && !isa_(v, @"UIStackView")) return;
		if (s.width * s.height > all.width * all.height / 2) return;
	}
	if (!active()) return;
	SimaxOver* o = [SimaxOver new];
	o.v = v;
	o.to = to;
	o.since = CACurrentMediaTime();
	o.sure = page || moving(v);
	if (!g_over) g_over = [NSMutableArray array];
	[g_over addObject:o];
	if (g_over.count == 1) dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 250 * NSEC_PER_MSEC), dispatch_get_main_queue(), ^{ look(); });
}

void simax_events_start(const char* dir, const char* udid) {
	int n = snprintf(g_file, sizeof(g_file), "%s/x86sim-ax-%s-events.jsonl", dir, udid);
	if (n <= 0 || n >= (int)sizeof(g_file)) return;
	hook([UIViewController class], @selector(viewDidAppear:), ^(id vc, id _) { appeared(vc, YES); });
	hook([UIViewController class], @selector(viewDidDisappear:), ^(id vc, id _) { appeared(vc, NO); });
	if (!springboard()) hook([UIView class], @selector(didAddSubview:), ^(id to, id v) { added(to, v); });
	// by name: tvOS's SDK has no constants for them
	for (NSString* k in @[ @"UIKeyboardDidShowNotification", @"UIKeyboardDidHideNotification" ])
		[NSNotificationCenter.defaultCenter addObserverForName:k object:nil queue:nil usingBlock:^(NSNotification* x) {
			id local = x.userInfo[@"UIKeyboardIsLocalUserInfoKey"];
			BOOL up = ![k containsString:@"Hide"];
			static BOOL was;
			if (up == was || (local && ![local boolValue])) return;
			was = up;
			note(@"keyboard", up ? @{} : @{ @"gone": @YES });
		}];
}
