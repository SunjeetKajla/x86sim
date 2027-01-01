#!/bin/sh
# The AppImage runtime: the small static program at the start of every AppImage, which mounts the rest and starts
# AppRun. Upstream's (github.com/AppImage/type2-runtime, a pinned commit) with build/appimage-runtime.patch: upstream's
# own now and then leaves its process and its mount behind for good once the app has ended (the patch says why).
# When upstream has it fixed, drop the patch and move the commit.
#   build/appimage-runtime.sh <dest>     writes dest/runtime, dest/LICENSE, dest/VERSION
#   RUNTIME_DL                           the source (default: dest's parent/appimage-runtime-build)
# Needs git and docker: built as upstream builds it, in Alpine (its musl makes a small static program), the image pinned
# by digest. Inside, apk checks its packages with Alpine's keys and upstream's install-dependencies.sh the libfuse and
# squashfuse archives with the SHA-256 it pins.
set -e
X=$(cd "$(dirname "$0")/.." && pwd)
REPO=https://github.com/AppImage/type2-runtime.git
COMMIT=fedfad51acc2860b2916a1eef32ba4a500ff31ef
ALPINE=alpine@sha256:bc21487101ae47172509130ee1092cc273a831968d64b617776d1f69c81e42ab # 3.21
DEST=${1:?usage: $0 <dest>}
PATCH=$X/build/appimage-runtime.patch
WANT="type2-runtime $COMMIT, $(cat "$PATCH" "$0" | sha256sum | cut -c1-16)"
if [ -f "$DEST/VERSION" ] && [ "$(cat "$DEST/VERSION")" = "$WANT" ] && [ -x "$DEST/runtime" ]; then
	echo "  $WANT (already there: $DEST)"
	exit 0
fi
for t in git docker; do
	command -v "$t" > /dev/null || { echo "appimage-runtime: $t is needed (see the top of build/appimage-runtime.sh)" >&2; exit 1; }
done
mkdir -p "$DEST"
DEST=$(cd "$DEST" && pwd)
S=${RUNTIME_DL:-$(dirname "$DEST")/appimage-runtime-build}
mkdir -p "$S"
S=$(cd "$S" && pwd)
[ -d "$S/.git" ] || git init -q "$S"
git -C "$S" cat-file -e "$COMMIT^{commit}" 2>/dev/null || git -C "$S" fetch -q --depth 1 "$REPO" "$COMMIT"
git -C "$S" checkout -q -f "$COMMIT"
git -C "$S" apply "$PATCH"
# what `<AppImage> --appimage-version` says
echo "https://github.com/AppImage/type2-runtime/commit/$COMMIT+x86sim" > "$S/src/runtime/version"
# the packages of upstream's scripts/docker/Dockerfile
docker run --rm --platform linux/amd64 -v "$S:/src:ro" -v "$DEST:/dest" "$ALPINE" sh -ec "
	apk add -q --no-cache bash alpine-sdk util-linux strace file autoconf automake libtool xz eudev-dev gettext-dev \
		linux-headers meson zstd-dev zstd-static zlib-dev zlib-static clang musl-dev mimalloc-dev
	cp -R /src /ws && cd /ws
	bash scripts/common/install-dependencies.sh
	bash scripts/build-runtime.sh
	install -m 755 -o $(id -u) -g $(id -g) out/runtime-x86_64 /dest/runtime"
{
	echo "The AppImage runtime (the program at the start of the AppImage): $REPO,"
	echo "commit $COMMIT, with x86Sim's build/appimage-runtime.patch, built by build/appimage-runtime.sh."
	echo "Under the license below. Linked in:"
	echo "  libfuse 3.15.0    LGPL-2.1       https://github.com/libfuse/libfuse (with patches/libfuse of the runtime)"
	echo "  squashfuse 0.5.2  BSD-2-Clause   https://github.com/vasi/squashfuse"
	echo "  zstd              BSD-3-Clause   https://github.com/facebook/zstd"
	echo "  zlib              Zlib           https://zlib.net"
	echo "  mimalloc          MIT            https://github.com/microsoft/mimalloc"
	echo "  musl              MIT            https://musl.libc.org"
	echo
	cat "$S/LICENSE"
} > "$DEST/LICENSE"
echo "$WANT" > "$DEST/VERSION"
echo "  $WANT: $DEST/runtime ($(stat -c %s "$DEST/runtime") bytes, sha256 $(sha256sum < "$DEST/runtime" | cut -c1-16))"
