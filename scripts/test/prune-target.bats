#!/usr/bin/env bats
# System tests for prune-target. Each test builds a fake target dir of build units and records,
# runs the real script against it through CARGO_TARGET_DIR, and checks which directories remain.
#
#   RQ1  a unit no record names is deleted
#   RQ2  a unit any record names is kept, empty folders in it too
#   RQ3  a crate directory left empty is deleted
#   RQ4  no records: exit nonzero, nothing deleted
#   RQ5  other profiles (release) are untouched
#   RQ6  an incremental directory untouched for over 7 days is deleted, a newer one kept
#   RQ7  while a cargo build holds the build directory's lock, nothing is deleted
#   RQ8  the lock is held while units are deleted, so no build starts mid-prune
#   RQ9  an empty record: exit nonzero, nothing deleted
#   RQ10 a record line not shaped <profile>/build/<crate>/<16 hex>: exit nonzero, nothing deleted
#   RQ11 records naming no unit on disk: exit nonzero, nothing deleted
#   RQ12 a target dir without cargo's CACHEDIR.TAG: exit nonzero, nothing deleted
#   RQ13 a directory under build/ not shaped <crate>/<16 hex> is untouched
#
# Not covered: the summary it prints, which is wording, and so whether an empty unit directory,
# deleted under RQ1 either way, counts in it.

bats_require_minimum_version 1.5.0

setup() {
	script="${PRUNE_TARGET_SCRIPT:-$BATS_TEST_DIRNAME/../prune-target}"
	export CARGO_TARGET_DIR="$BATS_TEST_TMPDIR/target"
	t="$CARGO_TARGET_DIR"
	mkdir -p "$t/units"
	echo 'Signature: 8a477f597d28d172789f06886806bc55' >"$t/CACHEDIR.TAG"
}

unit() {
	mkdir -p "$t/$1/out" "$t/$1/fingerprint"
	echo x >"$t/$1/out/artifact"
}

record() {
	local name="$1"
	shift
	printf '%s\n' "$@" >"$t/units/$name"
}

# Sets the modification time of $2 to $1 days ago; touch's relative dates are GNU only.
aged() {
	perl -e '$t = time - $ARGV[0] * 86400; utime $t, $t, $ARGV[1] or die' "$1" "$2"
}

tree() {
	(cd "$t" && find . -path ./units -prune -o -print | sort)
}

@test "RQ1 a unit no record names is deleted" {
	unit debug/build/loaf-core/aaaaaaaaaaaaaaaa
	unit debug/build/loaf-core/bbbbbbbbbbbbbbbb
	record build debug/build/loaf-core/aaaaaaaaaaaaaaaa

	run -0 bash "$script"

	[[ ! -e "$t/debug/build/loaf-core/bbbbbbbbbbbbbbbb" ]]
}

@test "RQ2 a unit any record names is kept" {
	unit debug/build/loaf-core/aaaaaaaaaaaaaaaa
	unit debug/build/loaf-desktop/cccccccccccccccc
	record build debug/build/loaf-core/aaaaaaaaaaaaaaaa
	record desktop debug/build/loaf-desktop/cccccccccccccccc

	run -0 bash "$script"

	[[ -f "$t/debug/build/loaf-core/aaaaaaaaaaaaaaaa/out/artifact" ]]
	[[ -f "$t/debug/build/loaf-desktop/cccccccccccccccc/out/artifact" ]]
}

@test "RQ3 a crate directory left empty is deleted" {
	unit debug/build/loaf-core/aaaaaaaaaaaaaaaa
	unit debug/build/old-crate/dddddddddddddddd
	record build debug/build/loaf-core/aaaaaaaaaaaaaaaa

	run -0 bash "$script"

	[[ ! -e "$t/debug/build/old-crate" ]]
}

@test "RQ4 no records: exit nonzero, nothing deleted" {
	unit debug/build/loaf-core/aaaaaaaaaaaaaaaa
	mkdir -p "$t/debug/incremental/loaf_core-0abc"
	aged 30 "$t/debug/incremental/loaf_core-0abc"
	before="$(tree)"

	run ! bash "$script"

	[[ "$(tree)" == "$before" ]]
}

@test "RQ5 other profiles are untouched" {
	unit debug/build/loaf-core/aaaaaaaaaaaaaaaa
	unit release/build/loaf-core/eeeeeeeeeeeeeeee
	record build debug/build/loaf-core/aaaaaaaaaaaaaaaa

	run -0 bash "$script"

	[[ -f "$t/release/build/loaf-core/eeeeeeeeeeeeeeee/out/artifact" ]]
}

@test "RQ6 an incremental directory untouched for over 7 days is deleted, a newer one kept" {
	unit debug/build/loaf-core/aaaaaaaaaaaaaaaa
	record build debug/build/loaf-core/aaaaaaaaaaaaaaaa
	mkdir -p "$t/debug/incremental/loaf_core-old" "$t/debug/incremental/loaf_core-new"
	aged 8 "$t/debug/incremental/loaf_core-old"
	aged 6 "$t/debug/incremental/loaf_core-new"

	run -0 bash "$script"

	[[ ! -e "$t/debug/incremental/loaf_core-old" ]]
	[[ -d "$t/debug/incremental/loaf_core-new" ]]
}

@test "RQ7 while a cargo build holds the build directory's lock, nothing is deleted" {
	unit debug/build/loaf-core/aaaaaaaaaaaaaaaa
	unit debug/build/loaf-core/bbbbbbbbbbbbbbbb
	record build debug/build/loaf-core/aaaaaaaaaaaaaaaa
	# Held the way cargo holds it: flock, exclusive, for as long as the build runs.
	perl -e 'use Fcntl ":flock"; open(my $h, ">>", $ARGV[0]) or die; flock($h, LOCK_EX) or die;
		open(my $r, ">", $ARGV[1]) or die; close $r; sleep 30' \
		"$t/debug/.cargo-build-lock" "$BATS_TEST_TMPDIR/held" 3>&- &
	holder=$!
	while [[ ! -e "$BATS_TEST_TMPDIR/held" ]]; do sleep 0.1; done

	run perl -e 'alarm 2; exec @ARGV' bash "$script"
	kill "$holder"

	((status != 0))
	[[ -d "$t/debug/build/loaf-core/bbbbbbbbbbbbbbbb" ]]
}

@test "RQ8 the lock is held while units are deleted" {
	unit debug/build/loaf-core/aaaaaaaaaaaaaaaa
	unit debug/build/loaf-core/bbbbbbbbbbbbbbbb
	record build debug/build/loaf-core/aaaaaaaaaaaaaaaa
	# du sizes each unit just before it is deleted; the shim asks then whether the lock is free.
	mkdir -p "$BATS_TEST_TMPDIR/bin"
	cat >"$BATS_TEST_TMPDIR/bin/du" <<-SHIM
		#!/usr/bin/env bash
		perl -e 'use Fcntl ":flock"; open(my \$h, ">>", \$ARGV[0]) or die; print((flock(\$h, LOCK_EX|LOCK_NB) ? "free" : "held"), "\\n")' \\
			"$t/debug/.cargo-build-lock" >>"$BATS_TEST_TMPDIR/lock-states"
		exec $(command -v du) "\$@"
	SHIM
	chmod +x "$BATS_TEST_TMPDIR/bin/du"

	PATH="$BATS_TEST_TMPDIR/bin:$PATH" run -0 bash "$script"

	[[ "$(cat "$BATS_TEST_TMPDIR/lock-states")" == held ]]
}

@test "RQ2 a recorded unit keeps its empty folders" {
	mkdir -p "$t/debug/build/proc-macro2/aaaaaaaaaaaaaaaa/out" "$t/debug/build/proc-macro2/aaaaaaaaaaaaaaaa/run"
	echo x >"$t/debug/build/proc-macro2/aaaaaaaaaaaaaaaa/run/output"
	record build debug/build/proc-macro2/aaaaaaaaaaaaaaaa

	run -0 bash "$script"

	[[ -d "$t/debug/build/proc-macro2/aaaaaaaaaaaaaaaa/out" ]]
}

# Asserts the script refuses and the target tree is as it was.
refuses() {
	local before
	before="$(tree)"
	run ! bash "$script"
	[[ "$(tree)" == "$before" ]]
}

@test "RQ9 an empty record refuses" {
	unit debug/build/loaf-core/aaaaaaaaaaaaaaaa
	unit debug/build/loaf-core/bbbbbbbbbbbbbbbb
	record build debug/build/loaf-core/aaaaaaaaaaaaaaaa
	: >"$t/units/clippy"

	refuses
}

@test "RQ10 a record line not shaped like a unit refuses" {
	unit debug/build/loaf-core/aaaaaaaaaaaaaaaa
	unit debug/build/loaf-core/bbbbbbbbbbbbbbbb
	record build debug/build/loaf-core/aaaaaaaaaaaaaaaa debug/build/loaf-core-0123/out

	refuses
}

@test "RQ11 records naming no unit on disk refuse" {
	unit debug/build/loaf-core/aaaaaaaaaaaaaaaa
	unit debug/build/loaf-core/bbbbbbbbbbbbbbbb
	record build debug/build/loaf-core/cccccccccccccccc

	refuses
}

@test "RQ12 a target dir without CACHEDIR.TAG refuses" {
	unit debug/build/loaf-core/aaaaaaaaaaaaaaaa
	unit debug/build/loaf-core/bbbbbbbbbbbbbbbb
	record build debug/build/loaf-core/aaaaaaaaaaaaaaaa
	rm "$t/CACHEDIR.TAG"

	refuses
}

@test "RQ13 a directory under build/ not shaped like a unit is untouched" {
	unit debug/build/loaf-core/aaaaaaaaaaaaaaaa
	record build debug/build/loaf-core/aaaaaaaaaaaaaaaa
	mkdir -p "$t/debug/build/loaf-core-0123456789abcdef/out"
	echo x >"$t/debug/build/loaf-core-0123456789abcdef/out/artifact"
	mkdir -p "$t/debug/build/loaf-core/notahash/out"
	echo x >"$t/debug/build/loaf-core/notahash/out/artifact"

	run -0 bash "$script"

	[[ -f "$t/debug/build/loaf-core-0123456789abcdef/out/artifact" ]]
	[[ -f "$t/debug/build/loaf-core/notahash/out/artifact" ]]
}
