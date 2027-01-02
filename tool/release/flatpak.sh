#!/usr/bin/env bash
# Commits the Linux app folder to the Flatpak repo, signed, keeping three
# builds.
# usage: flatpak.sh <version> <repo dir>
set -euo pipefail
version="$1"
repo="$2"
# Inside the checkout, not mktemp: flatpak-builder keeps its state in
# ./.flatpak-builder and refuses a build dir on another filesystem, which
# /tmp is inside the CI container.
build="build/flatpak"

# A keyring of this script's own, gone when it ends however it ends.
GNUPGHOME="$(mktemp -d)"
export GNUPGHOME
trap 'gpgconf --kill gpg-agent 2>/dev/null || true; rm -rf "$GNUPGHOME"' EXIT
echo "$FLATPAK_GPG_PRIVATE_KEY" | gpg --batch --import
# Imported into the keyring; nothing run below reads it from the environment.
unset FLATPAK_GPG_PRIVATE_KEY
key="$(gpg --list-secret-keys --with-colons | awk -F: '/^fpr/ {print $10; exit}')"
[ -n "$key" ] || {
	echo "::error::FLATPAK_GPG_PRIVATE_KEY holds no signing key" >&2
	exit 1
}

flatpak-builder --force-clean --disable-rofiles-fuse \
	--repo="$repo" --default-branch=stable \
	--gpg-sign="$key" --subject="Loaf Chat $version" \
	"$build" crates/loaf-desktop/linux/moe.loaf.chat.yml

# This build and the two before it.
flatpak build-update-repo --prune --prune-depth=2 --gpg-sign="$key" \
	--title="Loaf Chat" "$repo"
