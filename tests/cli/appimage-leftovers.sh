#!/bin/bash
# x86Sim: the AppImage runtime (build/appimage-runtime.sh) leaves no process and no mount behind once its app has ended.
#
#   tests/cli/appimage-leftovers.sh RUNTIME [RUNS]
#
# A small app that, as x86sim does, goes on outside its mount: started RUNS times (default 2000, about 10 s), eight at
# once. Upstream's runtime left about 1 in 120 behind, so 2000 runs without a leftover are no luck. Then once with
# SIGTERM ignored by the caller, where upstream's left one every time. Needs mksquashfs, fusermount3 and /dev/fuse.
set -u
RT=$(readlink -f "${1:?usage: $0 RUNTIME [RUNS]}"); N=${2:-2000}
for t in mksquashfs fusermount3; do command -v $t > /dev/null || { echo "$t is needed"; exit 2; }; done
W=$(mktemp -d "${TMPDIR:-/tmp}/appimage-leftovers.XXXXXX"); W=$(readlink -f "$W")
mounts() { grep -c " $W/" /proc/mounts; }
keepers() {  # the PIDs of the processes that run our AppImage's own program, the runtime
	for p in /proc/[0-9]*; do [ "$(readlink "$p/exe" 2> /dev/null)" = "$W/app.AppImage" ] && echo "${p#/proc/}"; done
}
finish() {
	for m in "$W"/.mount_*; do [ -d "$m" ] && { ls "$m" > /dev/null; fusermount3 -uz "$m" 2> /dev/null; }; done
	sleep 0.5
	for p in $(keepers); do kill -KILL "$p"; done
	[ "$(mounts)" = 0 ] && rm -rf "$W"
}
trap finish EXIT
mkdir "$W/app"
head -c 200000 /dev/urandom > "$W/app/file"
printf '#!/bin/sh\ncat "$APPDIR/file" > /dev/null\necho ran\nexec sleep 0.03\n' > "$W/app/AppRun"
chmod +x "$W/app/AppRun"
mksquashfs "$W/app" "$W/fs" -quiet -no-progress > /dev/null || exit 2
cat "$RT" "$W/fs" > "$W/app.AppImage"
chmod +x "$W/app.AppImage"
export TMPDIR=$W
fail=0
check() {  # <what> <runs expected> <file with their output>: every run ran, and nothing is left (within 5 s)
	for _ in $(seq 50); do [ "$(mounts)" = 0 ] && break; sleep 0.1; done
	ran=$(grep -cx ran "$3"); left=$(mounts); stay=$(keepers | wc -l)
	if [ "$ran" = "$2" ] && [ "$left" = 0 ] && [ "$stay" = 0 ]; then echo "ok   $1: $ran runs, nothing left"
	else echo "FAIL $1: $ran of $2 ran, $left mounts and $stay processes left"; grep -vx ran "$3" | head -5; fail=1; fi
}
seq "$N" | xargs -P 8 -I{} "$W/app.AppImage" > "$W/out" 2>&1
check "started again and again" "$N" "$W/out"
(trap '' TERM; exec "$W/app.AppImage") > "$W/out2" 2>&1
check "SIGTERM ignored by the caller" 1 "$W/out2"
exit $fail
