#!/usr/bin/env bash
# Builds the macOS release: the app bundle with Sparkle and the libraries it
# links inside it, signed with Developer ID and the hardened runtime, packed
# as a DMG, notarized and stapled. It creates nothing in the Apple account.
# Run on an Apple silicon Mac from the repo root.
#
# With APPLE_SIGNING_IDENTITY=- the bundle is signed ad hoc and the DMG is
# left unsigned and unnotarized: no certificate, no secret, nothing sent to
# Apple. That build is for trying the updater on this Mac and is never
# published.
# usage: macos.sh <version> <build> <out dir>
set -euo pipefail

version="$1"
build="$2"
out="$3"
identity="${APPLE_SIGNING_IDENTITY:-Developer ID Application: CHRISTOPHER ETIENNE THOMAS (6W2A5N37N3)}"
entitlements="crates/loaf-desktop/macos/Loaf Chat.entitlements"
fail() {
	echo "::error::$1" >&2
	exit 1
}

secrets=(NOTARY_KEY_P8 NOTARY_KEY_ID NOTARY_ISSUER_ID MACOS_CERTIFICATE_P12 MACOS_CERTIFICATE_PASSWORD)
work="$(mktemp -d)"
keychain="$work/release.keychain-db"
# The key and the keychain must not outlive the script, however it ends.
# mktemp made $work private to this user.
trap 'security delete-keychain "$keychain" 2>/dev/null || true; rm -rf "$work"' EXIT
mkdir -p "$out"

if [ "$identity" != - ]; then
	# Before a long build, not after it.
	for name in "${secrets[@]}"; do
		[ -n "${!name:-}" ] || fail "$name is missing or empty"
	done
fi

# The builds run third-party code (build scripts, proc macros); none of it
# needs a secret. They run before any secret is decoded to disk or put in a
# keychain, and with every secret out of their environment, as everything
# else below runs.
clean=(env)
for name in "${secrets[@]}"; do
	clean+=(-u "$name")
done

"${clean[@]}" LOAF_VERSION="$version" mise exec -- \
	cargo build --release -p loaf-desktop --locked
"${clean[@]}" mise exec -- cargo build -p loaf-release --locked
loaf_release=("${clean[@]}" target/debug/loaf-release)

# Only now, with the builds done, do the certificate and the notary key
# leave the environment for a keychain and a file of our own.
if [ "$identity" = - ]; then
	# Apple's timestamp server and the hardened runtime both need a
	# certificate: the runtime only loads libraries signed by the app's team.
	sign=(codesign --force --sign -)
else
	echo "$NOTARY_KEY_P8" | base64 --decode >"$work/key.p8"
	# A keychain of our own, so codesign can use the certificate unattended.
	security create-keychain -p "" "$keychain"
	security set-keychain-settings "$keychain"
	security unlock-keychain -p "" "$keychain"
	echo "$MACOS_CERTIFICATE_P12" | base64 --decode >"$work/certificate.p12"
	security import "$work/certificate.p12" -k "$keychain" \
		-P "$MACOS_CERTIFICATE_PASSWORD" -T /usr/bin/codesign
	# Imported; the decoded file has no more work to do on disk.
	rm -f "$work/certificate.p12"
	security set-key-partition-list -S apple-tool:,apple: -s -k "" "$keychain" >/dev/null
	security list-keychains -d user -s "$keychain" login.keychain-db
	security find-identity -v -p codesigning "$keychain" | grep -q '"Developer ID Application' ||
		fail "the P12 holds no Developer ID Application identity"
	sign=(codesign --force --sign "$identity" --options runtime --timestamp)
fi

app="$work/Loaf Chat.app"
binary="$app/Contents/MacOS/loaf-desktop"
frameworks="$app/Contents/Frameworks"
plist="$app/Contents/Info.plist"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" "$frameworks"
cp crates/loaf-desktop/macos/Info.plist "$plist"
cp crates/loaf-desktop/macos/AppIcon.icns "$app/Contents/Resources/AppIcon.icns"
cp target/release/loaf-desktop "$binary"
[ "$(lipo -archs "$binary")" = arm64 ] || fail "the build is $(lipo -archs "$binary"), not arm64"
plutil -replace CFBundleShortVersionString -string "$version" "$plist"
# Sparkle compares this one.
plutil -replace CFBundleVersion -string "$build" "$plist"

# The libraries `file` links that are not macOS's own, one path a line.
foreign_libraries() {
	otool -L "$1" | awk 'NR > 1 { print $1 }' | grep -Ev '^(/usr/lib/|/System/|@executable_path/)' || true
}
# Copies every such library of `file` into the bundle, and theirs in turn,
# and points `file` at the copies.
# usage: bundle_libraries <file>
bundle_libraries() {
	local file="$1" library name
	while IFS= read -r library; do
		[ -n "$library" ] || continue
		[ -f "$library" ] || fail "$file links $library, which is not a file to copy"
		name="$(basename "$library")"
		install_name_tool -change "$library" "@executable_path/../Frameworks/$name" "$file"
		if [ ! -e "$frameworks/$name" ]; then
			cp -L "$library" "$frameworks/$name"
			chmod u+w "$frameworks/$name"
			install_name_tool -id "@executable_path/../Frameworks/$name" "$frameworks/$name"
			bundle_libraries "$frameworks/$name"
		fi
	done < <(foreign_libraries "$file")
}
bundle_libraries "$binary"

# The oldest macOS that can run the bundle is the newest one any of its code
# was built for: Homebrew's libraries are built for the runner's own.
minimum="$(for code in "$binary" "$frameworks"/*.dylib; do
	[ -e "$code" ] || continue
	vtool -show-build "$code" | awk '$1 == "minos" { print $2 }'
done | sort -V | tail -n 1)"
[ -n "$minimum" ] || fail "no code in the bundle names the macOS it was built for"
plutil -replace LSMinimumSystemVersion -string "$minimum" "$plist"
# The feed says the same, so Sparkle leaves an older Mac where it is.
echo "$minimum" >"$out/minimum-macos.txt"

# Sparkle goes in, configured, with its own code signed; then the libraries,
# then the app around them.
"${loaf_release[@]}" embed-sparkle "$app" target/sparkle "$identity"
for library in "$frameworks"/*.dylib; do
	[ -e "$library" ] || continue
	"${sign[@]}" "$library"
done
"${sign[@]}" --entitlements "$entitlements" "$app"

# Gates. Never ship an app that would not launch, or not update.
leftover="$(for code in "$binary" "$frameworks"/*.dylib; do
	[ -e "$code" ] || continue
	foreign_libraries "$code"
done)"
[ -z "$leftover" ] || fail "the bundle still links outside itself: $(echo "$leftover" | paste -sd ";" -)"
"${loaf_release[@]}" verify-sparkle "$app"
info() { /usr/libexec/PlistBuddy -c "Print :$1" "$plist" 2>/dev/null; }
[ "$(info CFBundleShortVersionString)" = "$version" ] ||
	fail "the app's version is $(info CFBundleShortVersionString), not $version"
# A wrong build publishes an update that never installs, or one that
# installs forever.
[ "$(info CFBundleVersion)" = "$build" ] ||
	fail "the app's build is $(info CFBundleVersion), not $build"
if [ "$identity" != - ]; then
	# Read whole first: grep -q would close the pipe early, and pipefail would
	# count codesign's SIGPIPE as a failure.
	codesign -dvv "$app" >"$work/signature.txt" 2>&1
	grep -q '^Authority=Developer ID Application' "$work/signature.txt" ||
		fail "the app is not signed with Developer ID"
	# Notarization requires the hardened runtime.
	grep -q '^CodeDirectory .*flags=.*runtime' "$work/signature.txt" ||
		fail "the app is not signed with the hardened runtime"
	codesign -d --entitlements - --xml "$app" >"$work/app.entitlements"
	for entitlement in com.apple.security.device.audio-input com.apple.security.device.camera; do
		[ "$(/usr/libexec/PlistBuddy -c "Print :$entitlement" "$work/app.entitlements" 2>/dev/null)" = true ] ||
			fail "the app lacks $entitlement: calls would have no microphone or camera"
	done
fi

stage="$work/dmg"
mkdir "$stage"
cp -R "$app" "$stage/"
ln -s /Applications "$stage/Applications"
dmg="$out/Loaf-Chat-$version.dmg"
hdiutil create -volname "Loaf Chat" -srcfolder "$stage" -ov -format UDZO "$dmg"
[ "$identity" != - ] || exit 0
codesign --force --timestamp --sign "$identity" "$dmg"

# A nonzero exit is judged by the status below, so the log can be fetched first.
submission="$(xcrun notarytool submit "$dmg" --key "$work/key.p8" \
	--key-id "$NOTARY_KEY_ID" --issuer "$NOTARY_ISSUER_ID" --wait \
	--output-format json)" || true
echo "$submission"
status="$(plutil -extract status raw -o - - <<<"$submission" 2>/dev/null || true)"
if [ "$status" != "Accepted" ]; then
	id="$(plutil -extract id raw -o - - <<<"$submission" 2>/dev/null || true)"
	# The log says why; without it a rejection is a dead end.
	[ -n "$id" ] && xcrun notarytool log "$id" --key "$work/key.p8" \
		--key-id "$NOTARY_KEY_ID" --issuer "$NOTARY_ISSUER_ID" || true
	fail "notarization did not end Accepted (status: ${status:-none})"
fi
xcrun stapler staple "$dmg"
