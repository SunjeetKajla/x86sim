// x86Sim: the tree XCUITest sees of an app (op `xctree`; host side core axtree.rs, for Maestro flows).
//
// simax's own walk (simax.m) is made for agents: one element per row, its texts joined, containers left out. XCUITest's
// queries, and what is built on them, see the whole tree: a cell, the texts in it, the table around it, rows scrolled out
// of view. UIKit's accessibility bundle builds that tree in the app, and XCTest asks for it through the accessibility
// server; this asks for it in the process.
#include <TargetConditionals.h>
#if TARGET_OS_WATCH
#include <AvailabilityInternal.h>
#undef __API_UNAVAILABLE_PLATFORM_watchos
#define __API_UNAVAILABLE_PLATFORM_watchos watchos,introduced=2.0
#endif
#import <UIKit/UIKit.h>
#include <dlfcn.h>
#include <objc/message.h>
#include "simax.h"

// The accessibility server's numbers of the attributes (kAXXCAttribute... are their names), and what XCUITest calls them
enum { kLabel = 2001, kFrame = 2003, kTraits = 2004, kValue = 2006, kIdentifier = 5019, kPlaceholder = 5043, kElementType = 5058 };

static NSString* text(id v) {
	if ([v respondsToSelector:@selector(string)]) v = [v string];   // AXAttributedString
	return s_(v);
}

static void flat(NSDictionary* n, NSInteger parent, NSMutableArray* out) {
	static bool (*rect_of)(const void*, int, void*);
	if (!rect_of) rect_of = dlsym(RTLD_DEFAULT, "AXValueGetValue");
	NSDictionary* a = n[@"UIAccessibilitySnapshotKeyAttributes"];
	NSMutableDictionary* e = [NSMutableDictionary dictionaryWithObject:@(parent) forKey:@"parent"];
	CGRect f = CGRectZero;
	id fv = a[@(kFrame)];
	if (fv && rect_of) rect_of((__bridge const void*)fv, 3 /* kAXValueCGRectType */, &f);
	// (a frame can be infinite: no JSON number)
	if (isfinite(f.origin.x + f.origin.y + f.size.width + f.size.height)) e[@"frame"] = @[ @(f.origin.x), @(f.origin.y), @(f.size.width), @(f.size.height) ];
	e[@"type"] = a[@(kElementType)] ?: @0;
	unsigned long long traits = [a[@(kTraits)] unsignedLongLongValue];
	if (traits & UIAccessibilityTraitSelected) e[@"selected"] = @YES;
	if (traits & UIAccessibilityTraitNotEnabled) e[@"enabled"] = @NO;
	e[@"label"] = text(a[@(kLabel)]);
	e[@"id"] = text(a[@(kIdentifier)]);
	NSString *v = text(a[@(kValue)]), *p = text(a[@(kPlaceholder)]);
	e[@"hint"] = p;
	// an empty field's value is its placeholder here, and none in XCUITest
	if (v && ![v isEqualToString:p]) e[@"value"] = v;
	NSInteger me = out.count;
	[out addObject:e];
	for (NSDictionary* c in n[@"UIAccessibilitySnapshotKeyChildren"]) flat(c, me, out);
}

// The app's tree, parents before children; nil: this UIKit has none. `modal`: a modal view hides what is behind it
// (XCTest's snapshotKeyHonorModalViews)
NSArray* simax_test_tree(BOOL modal) {
	SEL s = NSSelectorFromString(@"_accessibilityUserTestingSnapshotDescendantsWithAttributes:maxDepth:maxChildren:maxArrayCount:honorsModalViews:");
	UIApplication* app = UIApplication.sharedApplication;
	if (![app respondsToSelector:s]) return nil;
	NSArray* want = @[ @(kLabel), @(kFrame), @(kTraits), @(kValue), @(kIdentifier), @(kPlaceholder), @(kElementType) ];
	NSDictionary* t = ((id(*)(id, SEL, id, NSUInteger, NSUInteger, NSUInteger, BOOL))objc_msgSend)(app, s, want, 60, INT_MAX, INT_MAX, modal);
	NSMutableArray* out = [NSMutableArray array];
	if ([t isKindOfClass:[NSDictionary class]]) flat(t, -1, out);
	return out;
}
