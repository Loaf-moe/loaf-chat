#!/usr/bin/env bash
# Builds the Linux release: one app folder (the binary, the libraries a
# desktop does not already have, the desktop entry, the icons), packed as an
# AppImage and as bundle.tar, which the Flatpak packs. Run on Ubuntu 24.04
# from the repo root: what it builds needs that glibc or newer.
# usage: linux.sh <version> <out dir>
set -euo pipefail
version="$1"
out="$2"
packaging="crates/loaf-desktop/linux"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
# Where the Flatpak manifest looks for it.
app="build/release/app"
rm -rf "$app"
mkdir -p "$out" "$app/bin" "$app/lib" "$app/share/applications" "$app/share/metainfo" \
	"$app/share/icons/hicolor/512x512/apps" "$app/share/icons/hicolor/scalable/apps"

# The binary looks for its libraries beside itself first, so the bundled
# ones are found in the AppImage and under /app alike.
# shellcheck disable=SC2016
LOAF_VERSION="$version" mise exec -- cargo rustc --release -p loaf-desktop --locked \
	--bin loaf-desktop -- -C link-arg='-Wl,-rpath,$ORIGIN/../lib'
cp target/release/loaf-desktop "$app/bin/loaf-desktop"

# Every desktop, and the Flatpak runtime, has its own of these: glibc and
# the compiler's runtime, the graphics and windowing stack, fonts, sound and
# PipeWire. Everything else the binary links goes in the folder.
system='^(ld-linux.*|linux-vdso|libc|libm|libdl|libpthread|librt|libresolv|libgcc_s|libstdc\+\+|libz|libbz2|libbrotli.*|libexpat|libffi|libpcre2-.*|libbsd|libmd|libfreetype|libpng16|libfontconfig|libX.*|libxcb.*|libxkbcommon.*|libwayland-.*|libdrm|libgbm|libva.*|libasound|libpulse.*|libpipewire-.*|libdbus-1|libglib-2\.0|libgobject-2\.0|libgio-2\.0|libgmodule-2\.0)\.so'
ldd "$app/bin/loaf-desktop" >"$work/ldd.txt"
if grep 'not found' "$work/ldd.txt"; then
	echo "::error::the build links libraries this machine does not have" >&2
	exit 1
fi
while read -r name _ path _; do
	# Lines without a path are the loader and the kernel's own.
	[[ "$path" == /* ]] || continue
	[[ "$name" =~ $system ]] && continue
	cp -L "$path" "$app/lib/$name"
	echo "bundled $name"
done <"$work/ldd.txt"

entry="$(<"$packaging/moe.loaf.chat.desktop")"
printf '%s\n' "${entry//@EXEC@/loaf-desktop}" >"$app/share/applications/moe.loaf.chat.desktop"
cp "$packaging/moe.loaf.chat.metainfo.xml" "$app/share/metainfo/"
cp "$packaging/moe.loaf.chat.png" "$app/share/icons/hicolor/512x512/apps/"
cp "$packaging/moe.loaf.chat.svg" "$app/share/icons/hicolor/scalable/apps/"

# Tarred: artifacts drop the executable bit, and the Flatpak packs it.
tar -cf "$out/bundle.tar" -C build/release app

appdir="$work/Loaf-Chat.AppDir"
mkdir -p "$appdir"
cp -r "$app" "$appdir/usr"
cp "$app/share/applications/moe.loaf.chat.desktop" "$packaging/moe.loaf.chat.png" "$appdir/"
cat >"$appdir/AppRun" <<'EOF'
#!/bin/sh
exec "$(dirname "$(readlink -f "$0")")/usr/bin/loaf-desktop" "$@"
EOF
chmod +x "$appdir/AppRun"

# Pinned: this tool packs the app. To bump, download the new tagged
# release's x86_64 asset, run `sha256sum` on it, and update both lines.
tool_url=https://github.com/AppImage/appimagetool/releases/download/1.9.1/appimagetool-x86_64.AppImage
tool_sha=ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0
curl -fsSL -o "$work/appimagetool" "$tool_url"
echo "$tool_sha  $work/appimagetool" | sha256sum -c -
chmod +x "$work/appimagetool"

# Pinned: the tool would otherwise fetch the floating `continuous` runtime,
# which becomes the head of the file the feed signs. To bump, take the
# `runtime-x86_64` asset of a tagged AppImage/type2-runtime release, run
# `sha256sum` on it, and update both lines.
runtime_url=https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-x86_64
runtime_sha=2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d
curl -fsSL -o "$work/runtime" "$runtime_url"
echo "$runtime_sha  $work/runtime" | sha256sum -c -

# Runners have no FUSE, so the tool unpacks itself to run.
ARCH=x86_64 "$work/appimagetool" --appimage-extract-and-run \
	--runtime-file "$work/runtime" "$appdir" "$out/Loaf-Chat-$version-x86_64.AppImage"
