// Enters a function of the shared cache through a jump to ours: dyld's interposing does not reach callers inside the cache
#pragma once
#include <libkern/OSCacheControl.h>
#include <mach/mach.h>
#include <stdint.h>
#include <string.h>
#include <sys/mman.h>
#include <unistd.h>

// Returns the way around the jump, also in *real before the first caller comes through: the four instructions the jump took the place of, then
// the rest of the function. NULL, and nothing changed, where one of them depends on its address.
static void* shim_enter(void* fn, void* ours, void** real)
{
	uint32_t* at = (uint32_t*) ((uintptr_t) fn & 0xfffffffffull);   // (without a pointer signature)
	const size_t page = (size_t) getpagesize();
	const uintptr_t from = (uintptr_t) at & ~(page - 1), to = ((uintptr_t) (at + 4) + page - 1) & ~(page - 1);
	for (int i = 0; i < 4; i++)
		if ((at[i] & 0x1f000000) == 0x10000000 || (at[i] & 0x7c000000) == 0x14000000 || (at[i] & 0xff000000) == 0x54000000 ||
		    (at[i] & 0x7c000000) == 0x34000000 || (at[i] & 0x3b000000) == 0x18000000)   // adr(p), b / bl, b.cond, cb(n)z / tb(n)z, ldr =
			return NULL;
	uint32_t* around = mmap(NULL, page, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANON, -1, 0);
	if (around == MAP_FAILED)
		return NULL;
	const uint32_t jump[2] = {0x58000050, 0xd61f0200};   // ldr x16, .+8; br x16; the address
	const void* rest = at + 4;
	memcpy(around, at, 16);
	memcpy(around + 4, jump, 8);
	memcpy(around + 6, &rest, 8);
	if (mprotect(around, page, PROT_READ | PROT_EXEC) ||
	    vm_protect(mach_task_self(), from, to - from, 0, VM_PROT_READ | VM_PROT_WRITE | VM_PROT_COPY)) {
		munmap(around, page);
		return NULL;
	}
	*real = around;   // (the libraries that vm_protect and the cache flush below go through may call the function)
	memcpy(at + 2, &ours, 8);
	memcpy(at, jump, 8);
	vm_protect(mach_task_self(), from, to - from, 0, VM_PROT_READ | VM_PROT_EXECUTE);
	sys_icache_invalidate(around, 32);
	sys_icache_invalidate(at, 16);
	return around;
}
