#!/usr/bin/env bats
# System tests for cargo-units. Each test runs the real script with cargo shimmed on PATH: the
# shim logs its arguments, prints canned JSON messages and exits with a chosen status.
#
#   RQ1  a compiled unit's directory is recorded, fresh or not
#   RQ2  a build script run's out_dir unit is recorded
#   RQ3  a file outside a unit directory, linked to none, is not recorded
#   RQ4  cargo failing: its status is returned and the earlier record is kept
#   RQ5  cargo gets the arguments given, with the JSON message format added
#   RQ6  `cargo nextest` gets the format as --cargo-message-format; its own flag is for results
#   RQ7  an uplifted binary, which cargo names instead of its unit's file, records the unit it
#        is a hard link to
#   RQ8  cargo succeeding with no unit in its output (a changed format or layout): exit nonzero,
#        the earlier record kept
#
# Not covered: cargo's own output on stderr, which passes through untouched.

bats_require_minimum_version 1.5.0

setup() {
	script="${CARGO_UNITS_SCRIPT:-$BATS_TEST_DIRNAME/../cargo-units}"
	export CARGO_TARGET_DIR="$BATS_TEST_TMPDIR/target"
	mkdir -p "$BATS_TEST_TMPDIR/bin" "$CARGO_TARGET_DIR"
	t="$CARGO_TARGET_DIR"
	cat >"$BATS_TEST_TMPDIR/bin/cargo" <<SHIM
#!/usr/bin/env bash
printf '%s\n' "\$*" >"$BATS_TEST_TMPDIR/cargo.args"
cat "$BATS_TEST_TMPDIR/messages" 2>/dev/null
exit "\$(cat "$BATS_TEST_TMPDIR/status" 2>/dev/null || echo 0)"
SHIM
	chmod +x "$BATS_TEST_TMPDIR/bin/cargo"
	PATH="$BATS_TEST_TMPDIR/bin:$PATH"
}

messages() {
	printf '%s\n' "$@" >"$BATS_TEST_TMPDIR/messages"
}

artifact() {
	printf '{"reason":"compiler-artifact","fresh":%s,"filenames":["%s"]}' "$1" "$2"
}

@test "RQ1 a compiled unit's directory is recorded, fresh or not" {
	messages \
		"$(artifact true "$t/debug/build/cfg-if/2ca8404c7fffdc6f/out/libcfg_if-2ca8404c7fffdc6f.rlib")" \
		"$(artifact false "$t/debug/build/loaf-core/c3ebb64dcb08d92c/out/libloaf_core-c3ebb64dcb08d92c.rmeta")"

	run -0 bash "$script" build build --workspace

	[[ "$(cat "$t/units/build")" == "debug/build/cfg-if/2ca8404c7fffdc6f
debug/build/loaf-core/c3ebb64dcb08d92c" ]]
}

@test "RQ2 a build script run's out_dir unit is recorded" {
	messages '{"reason":"build-script-executed","out_dir":"'"$t"'/debug/build/proc-macro2/6722646b6212494e/out"}'

	run -0 bash "$script" build build

	[[ "$(cat "$t/units/build")" == "debug/build/proc-macro2/6722646b6212494e" ]]
}

@test "RQ3 a file outside a unit directory, linked to none, is not recorded" {
	messages \
		"$(artifact true "$t/debug/loaf-desktop")" \
		"$(artifact true "$t/debug/build/loaf-desktop/0b2414c3f129e729/out/loaf_desktop-0b2414c3f129e729")"

	run -0 bash "$script" desktop build -p loaf-desktop

	[[ "$(cat "$t/units/desktop")" == "debug/build/loaf-desktop/0b2414c3f129e729" ]]
}

@test "RQ4 cargo failing returns its status and keeps the earlier record" {
	mkdir -p "$t/units"
	printf '%s\n' debug/build/cfg-if/2ca8404c7fffdc6f >"$t/units/build"
	messages "$(artifact false "$t/debug/build/loaf-core/c3ebb64dcb08d92c/out/libloaf_core.rmeta")"
	echo 101 >"$BATS_TEST_TMPDIR/status"

	run -101 bash "$script" build build

	[[ "$(cat "$t/units/build")" == "debug/build/cfg-if/2ca8404c7fffdc6f" ]]
}

@test "RQ5 cargo gets the arguments given, with the JSON message format added" {
	messages "$(artifact false "$t/debug/build/cfg-if/2ca8404c7fffdc6f/out/libcfg_if.rmeta")"

	run -0 bash "$script" clippy clippy --workspace -- -D warnings

	[[ "$(cat "$BATS_TEST_TMPDIR/cargo.args")" == "clippy --workspace --message-format=json-render-diagnostics -- -D warnings" ]]
}

@test "RQ6 cargo nextest gets the format as --cargo-message-format" {
	messages "$(artifact false "$t/debug/build/cfg-if/2ca8404c7fffdc6f/out/libcfg_if.rmeta")"

	run -0 bash "$script" test nextest run --workspace

	[[ "$(cat "$BATS_TEST_TMPDIR/cargo.args")" == "nextest run --workspace --cargo-message-format=json-render-diagnostics" ]]
}

@test "RQ7 an uplifted binary records the unit it is a hard link to" {
	mkdir -p "$t/debug/build/loaf-desktop/595eccead14a0c55/out" "$t/debug/build/loaf-desktop/9657124285eb9400/out"
	echo binary >"$t/debug/build/loaf-desktop/595eccead14a0c55/out/loaf_desktop"
	echo other >"$t/debug/build/loaf-desktop/9657124285eb9400/out/loaf_desktop"
	ln "$t/debug/build/loaf-desktop/595eccead14a0c55/out/loaf_desktop" "$t/debug/loaf-desktop"
	messages "$(artifact true "$t/debug/loaf-desktop")"

	run -0 bash "$script" desktop build -p loaf-desktop

	[[ "$(cat "$t/units/desktop")" == "debug/build/loaf-desktop/595eccead14a0c55" ]]
}

@test "RQ8 cargo succeeding with no unit in its output fails and keeps the earlier record" {
	mkdir -p "$t/units"
	echo debug/build/loaf-core/c3ebb64dcb08d92c >"$t/units/build"
	messages '{"reason":"build-finished","success":true}'

	run ! bash "$script" build build

	[[ "$(cat "$t/units/build")" == "debug/build/loaf-core/c3ebb64dcb08d92c" ]]
}
