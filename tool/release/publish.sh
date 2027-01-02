#!/usr/bin/env bash
# Publishes a release from the jobs' artifacts: writes and signs the feeds,
# makes the GitHub Release public, then points get.loaf.moe at it. Needs
# GH_TOKEN, GITHUB_REPOSITORY, SPARKLE_PRIVATE_KEY and APPIMAGE_PRIVATE_KEY.
# usage: publish.sh <tag> <build> <artifacts dir>
set -euo pipefail
tag="$1"
build="$2"
artifacts="$3"
version="${tag#v}"
dist="$(mktemp -d)"
pages="$(mktemp -d)"
dmg="$artifacts/macos/Loaf-Chat-$version.dmg"
appimage="$artifacts/linux/Loaf-Chat-$version-x86_64.AppImage"
minimum_macos="$(<"$artifacts/macos/minimum-macos.txt")"

# A public Release is what installed apps are downloading from: replacing its
# files would leave the feed's signatures naming bytes that are gone.
if [ "$(gh release view "$tag" --json isDraft --jq .isDraft 2>/dev/null)" = false ]; then
	echo "::error::$tag is already published: release a higher version instead" >&2
	exit 1
fi

# Built while the keys are out of the environment: the build runs the
# dependencies' code.
env -u SPARKLE_PRIVATE_KEY -u APPIMAGE_PRIVATE_KEY -u GH_TOKEN \
	mise exec -- cargo build -p loaf-release --locked

# The feeds first, so a bad layout fails while nothing points at it yet.
# Only this step reads the signing keys.
env -u GH_TOKEN target/debug/loaf-release feeds "$version" "$build" "$dmg" "$minimum_macos" "$appimage" "$dist"
unset SPARKLE_PRIVATE_KEY APPIMAGE_PRIVATE_KEY
tar -xf "$artifacts/flatpak/repo.tar" -C "$dist"
tool/release/pages.sh "$dist" "$pages"

gh release view "$tag" >/dev/null 2>&1 ||
	gh release create "$tag" --draft \
		--title "Loaf Chat $version" --generate-notes
gh release upload "$tag" --clobber "$dmg" "$appimage"
# Public before any feed names them: a feed never points at a file that is
# not there.
gh release edit "$tag" --draft=false

# One commit, replaced each time: the branch keeps no history.
git -C "$pages" init -q -b gh-pages
git -C "$pages" add -A
git -C "$pages" -c user.name="loaf chat releases" -c user.email="releases@loaf.moe" \
	commit -q -m "Loaf Chat $version"
git -C "$pages" push --force \
	"https://x-access-token:${GH_TOKEN}@github.com/${GITHUB_REPOSITORY}.git" gh-pages
