// libarm64jit: purgeable memory. A program marks memory it can make again as volatile; the kernel may take its pages, and says so when the
// program wants the memory back (the old state is VM_PURGABLE_EMPTY). Darling keeps everything and answers "nonvolatile".
// ImageIO maps each picture it unpacks this way (mmap with VM_FLAGS_PURGABLE in the descriptor argument) and marks it volatile when nobody uses
// it any more: 22 MB on an idle home screen (the wallpaper's original beside CoreAnimation's converted copy, the widgets' pictures).
// XNU takes volatile memory when it needs room. Here it goes after kKeep seconds, so that a picture in use is not unpacked again and again.
// Only such shared mappings are followed, as long as nobody else can have their pages: a memory entry or a remap of one ends it (the GPU keeps
// the pages it was given). Everything else has Darling's answer.
#include "a64.h"
#include <chrono>
#include <cstdio>
#include <cstring>
#include <map>
#include <mutex>
#include <sys/mman.h>
#include <unistd.h>

namespace a64 {
namespace {
using Clock = std::chrono::steady_clock;
constexpr std::chrono::seconds kKeep{10};
enum State { kNonvolatile = 0, kVolatile = 1, kEmpty = 2 };  // VM_PURGABLE_*
struct Region { u64 end, inode; State state; Clock::time_point since; };
struct Regions { std::mutex mu; std::map<u64, Region> at; pid_t pid = getpid(); };
Regions &regions() { static Regions &r = *new Regions; return r; }
// a forked child has the parent's memory and maybe its lock: nothing is followed there
bool own() { return regions().pid == getpid(); }

// Calls f(start, end) for each writable mapping of the file `inode` in [a, b); with inode 0, returns the inode of the one at `a`
template <class F>
u64 mappings(u64 a, u64 b, u64 inode, F f) {
    FILE *m = fopen("/proc/self/maps", "re");
    if (!m) return 0;
    char l[512];
    u64 found = 0;
    while (fgets(l, sizeof l, m)) {
        unsigned long lo, hi, ino;
        char p[5];
        if (sscanf(l, "%lx-%lx %4s %*x %*x:%*x %lu", &lo, &hi, p, &ino) != 4 || hi <= a) continue;
        if (lo >= b) break;
        if (p[1] != 'w' || p[3] != 's' || !strstr(l, "/memfd:darling-shared-anonymous")) continue;
        if (!inode) { found = lo == a ? ino : 0; break; }
        if (ino == inode) f(lo < a ? a : lo, hi > b ? b : hi);
    }
    fclose(m);
    return found;
}

std::map<u64, Region>::iterator find(Regions &r, u64 a) {
    auto i = r.at.upper_bound(a);
    return i == r.at.begin() || a >= (--i)->second.end ? r.at.end() : i;
}

void purge_old() {
    Regions &r = regions();
    std::lock_guard l(r.mu);
    for (auto &[a, g] : r.at) {
        if (g.state != kVolatile || Clock::now() - g.since < kKeep) continue;
        bool gone = true;
        mappings(a, g.end, g.inode, [&](u64 lo, u64 hi) { gone = madvise((void *)lo, hi - lo, MADV_REMOVE) == 0 && gone; });
        if (gone) g.state = kEmpty;
        else g.since = Clock::now();
    }
}
}  // namespace

void purgeable_mapped(u64 a, u64 len) {
    if (!own()) return;
    Regions &r = regions();
    const u64 inode = mappings(a, a + len, 0, [](u64, u64) {});
    std::lock_guard l(r.mu);
    if (inode) r.at[a] = {a + len, inode, kNonvolatile, {}};
}

void purgeable_forget(u64 a, u64 len) {
    if (!own()) return;
    Regions &r = regions();
    std::lock_guard l(r.mu);
    for (auto i = r.at.begin(); i != r.at.end();) i = i->first < a + len && a < i->second.end ? r.at.erase(i) : std::next(i);
}

bool purgeable_control(u64 a, int control, int *state) {
    constexpr int kSet = 0, kGet = 1, kStateMask = 3;
    if (!own() || !state || (control != kSet && control != kGet)) return false;
    Regions &r = regions();
    std::unique_lock l(r.mu);
    const auto i = find(r, a);
    if (i == r.at.end()) return false;
    Region &g = i->second;
    const State old = g.state;
    if (control == kSet) {
        const int want = *state & kStateMask;
        if (want == kNonvolatile) g.state = kNonvolatile;
        else if (old == kNonvolatile) {
            g.state = kVolatile;
            g.since = Clock::now();
        }
    }
    *state = old;
    l.unlock();
    static std::once_flag once;
    if (control == kSet) std::call_once(once, [] { every(5, purge_old); });
    return true;
}
}  // namespace a64
