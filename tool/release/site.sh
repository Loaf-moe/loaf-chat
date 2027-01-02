#!/usr/bin/env bash
# Lays out get.loaf.moe's download page from its template and a latest.json.
# Separate from pages.sh so the page can be previewed without a release.
# usage: site.sh <latest.json> <out dir>
set -euo pipefail
feed="$1"
out="$2"
site="tool/release/site"
fonts="crates/loaf-desktop/assets/fonts"

version="$(jq -er '.version' "$feed")"
appimage_url="$(jq -er '.appimage.url' "$feed")"
# The DMG sits beside the AppImage on the same GitHub Release; see macos.sh.
dmg_url="https://github.com/Loaf-moe/loaf-chat/releases/download/v$version/Loaf-Chat-$version.dmg"

mkdir -p "$out/fonts"
sed -e "s|{{VERSION}}|$version|g" \
	-e "s|{{DMG_URL}}|$dmg_url|g" \
	-e "s|{{APPIMAGE_URL}}|$appimage_url|g" \
	"$site/index.html" >"$out/index.html"
# A placeholder left in means the template grew one this script doesn't fill.
if grep -n '{{' "$out/index.html"; then
	echo "unfilled placeholder in the download page" >&2
	exit 1
fi

# The design system's tokens and component styles, and the app icon.
cp "$site/tokens.css" "$site/bundle.css" "$site/icon.svg" "$out/"

# Plain names: brackets in a URL are asking for trouble. The OFL wants its
# licence to travel with the fonts.
cp "$fonts/Lora[wght].ttf" "$out/fonts/Lora.ttf"
cp "$fonts/Lora-Italic[wght].ttf" "$out/fonts/Lora-Italic.ttf"
cp "$fonts/Outfit[wght].ttf" "$out/fonts/Outfit.ttf"
cp "$fonts/IBMPlexMono-Regular.ttf" "$out/fonts/"
cp "$fonts/OFL-Lora.txt" "$fonts/OFL-Outfit.txt" "$fonts/OFL-IBMPlexMono.txt" "$out/fonts/"
