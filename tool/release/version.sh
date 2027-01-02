#!/usr/bin/env bash
# Checks a release tag and prints what the builds are stamped with, as
# GitHub output lines: `name=1.2.3` and `build=<number>`.
# usage: version.sh <tag>
set -euo pipefail
fail() {
	echo "::error::$1" >&2
	exit 1
}

tag="$1"

# Better to stop here than after two builds and a notarization.
for key in appimage.pub sparkle.pub flatpak.asc; do
	test -s "tool/release/keys/$key" || fail "tool/release/keys/$key is missing or empty"
done

git fetch -q origin rust
commit="$(git rev-parse "$tag^{commit}")"
git merge-base --is-ancestor "$commit" origin/rust || fail "the tag is not on rust"
name="${tag#v}"
[[ "$name" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || fail "tags look like v1.2.3"

echo "name=$name"
# Every updater compares this, so it only ever goes up. The Dart app's last
# build was 550 and its installs update to this one: 1000 keeps every build
# from this history above every build from that one.
echo "build=$((1000 + $(git rev-list --count "$commit")))"
