#!/usr/bin/env bash
#
# End-to-end Xvfb verification of the grab-on-root-before-map design.
#
# Builds alock-rs with --features test-auth and drives it together with
# examples/grabprobe, examples/sentinel and examples/xdrive. It proves:
#
#   * before the lock, a keypress reaches the focused sentinel window
#     (the unlocked control);
#   * while the locker (or a competing client) holds the root grabs,
#     injected keyboard/pointer input never reaches that sentinel;
#   * a wrong password keeps the locker running;
#   * the correct password unlocks it (exit status 0);
#   * when the grabs cannot be acquired within the retry budget the
#     locker exits non-zero with "could not grab" on stderr.
#
# An X server is required. When DISPLAY is unset the script re-execs
# itself under xvfb-run, so it can be started directly or under an
# existing xvfb-run.

set -euo pipefail

script_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
script_path="$script_dir/$(basename -- "${BASH_SOURCE[0]}")"
repo_root="$(cd -- "$script_dir/.." && pwd)"

# The checks need an X server. Re-exec under xvfb-run when no DISPLAY is
# present so the script also works when started directly. The guard flag
# keeps this from looping forever if xvfb-run cannot provide a display.
if [ -z "${DISPLAY:-}" ] && [ -z "${CHECK_LOCK_XVFB_REEXEC:-}" ]; then
	if command -v xvfb-run >/dev/null 2>&1; then
		export CHECK_LOCK_XVFB_REEXEC=1
		exec xvfb-run -a -s '-screen 0 1280x800x24' bash "$script_path" "$@"
	fi
	echo "check-lock-xvfb: DISPLAY is unset and xvfb-run is not available" >&2
	exit 1
fi

# --- binaries -------------------------------------------------------------

target_dir="${CARGO_TARGET_DIR:-$repo_root/target}"
bin_dir="$target_dir/debug"
alock="$bin_dir/alock-rs"
grabprobe="$bin_dir/examples/grabprobe"
sentinel="$bin_dir/examples/sentinel"
xdrive="$bin_dir/examples/xdrive"

echo "check-lock-xvfb: building alock-rs (test-auth) and the examples"
(cd "$repo_root" && cargo build --locked --features test-auth --bins --examples)

for binary in "$alock" "$grabprobe" "$sentinel" "$xdrive"; do
	if [ ! -x "$binary" ]; then
		echo "check-lock-xvfb: missing executable: $binary" >&2
		exit 1
	fi
done

# --- temporary files and cleanup ------------------------------------------

sentinel_log="$(mktemp)"
alock_log="$(mktemp)"
timeout_log="$(mktemp)"
grabprobe_log="$(mktemp)"

sentinel_pid=""
grabprobe_pid=""
alock_pid=""

cleanup() {
	local pid
	for pid in "$alock_pid" "$grabprobe_pid" "$sentinel_pid"; do
		if [ -n "$pid" ]; then
			kill "$pid" 2>/dev/null || true
		fi
	done
	rm -f "$sentinel_log" "$alock_log" "$timeout_log" "$grabprobe_log"
}
trap cleanup EXIT

# fail <message>: report a failure, dump the captured logs, exit non-zero.
fail() {
	echo "check-lock-xvfb: FAIL: $1" >&2
	echo "--- sentinel log ---" >&2
	cat "$sentinel_log" >&2 2>/dev/null || true
	echo "--- alock-rs log (lock run) ---" >&2
	cat "$alock_log" >&2 2>/dev/null || true
	echo "--- alock-rs log (timeout run) ---" >&2
	cat "$timeout_log" >&2 2>/dev/null || true
	echo "--- grabprobe log ---" >&2
	cat "$grabprobe_log" >&2 2>/dev/null || true
	exit 1
}

# wait_exit <pid> <timeout_s>: wait (bounded) for a background process to
# exit and store its exit status in WAIT_EXIT_RC. -1 means it was still
# running when the timeout expired (it has been killed by then).
WAIT_EXIT_RC=
wait_exit() {
	local pid=$1 timeout=$2
	local flag rc=0
	flag="$(mktemp -u)"
	(
		sleep "$timeout"
		: >"$flag"
		kill "$pid" 2>/dev/null
	) &
	local timer=$!
	wait "$pid" || rc=$?
	kill "$timer" 2>/dev/null || true
	wait "$timer" 2>/dev/null || true
	if [ -e "$flag" ]; then
		rm -f "$flag"
		WAIT_EXIT_RC=-1
	else
		WAIT_EXIT_RC=$rc
	fi
}

# wait_for_file <file> <timeout_s>: wait (bounded) until <file> is non-empty.
wait_for_file() {
	local file=$1 timeout=$2
	local ticks=$((timeout * 10))
	local i=0
	while [ ! -s "$file" ]; do
		i=$((i + 1))
		if [ "$i" -ge "$ticks" ]; then
			return 1
		fi
		sleep 0.1
	done
	return 0
}

# wait_for_line <file> <pattern> <timeout_s>: wait (bounded) until <file>
# contains <pattern> as a fixed string. Used to synchronise on log output a
# background process has already printed.
wait_for_line() {
	local file=$1 pattern=$2 timeout=$3
	local ticks=$((timeout * 10))
	local i=0
	while ! grep -qF "$pattern" "$file" 2>/dev/null; do
		i=$((i + 1))
		if [ "$i" -ge "$ticks" ]; then
			return 1
		fi
		sleep 0.1
	done
	return 0
}

# --- 1. sentinel and the unlocked control ---------------------------------

echo "check-lock-xvfb: starting sentinel, checking the unlocked control"
"$sentinel" "$sentinel_log" &
sentinel_pid=$!

# Give the sentinel time to map its window and take input focus.
sleep 0.5

# Unlocked control: this keypress must reach the focused sentinel.
"$xdrive" type a
wait_for_file "$sentinel_log" 5 ||
	fail "unlocked control: the sentinel recorded no events"

# The control proves delivery works. Truncate so the lock run starts empty.
: >"$sentinel_log"

# --- 2. contention and lock -----------------------------------------------

echo "check-lock-xvfb: contention (grabprobe hold 1500) and lock"

# A competing client grabs root for 1.5 s; the locker must wait it out.
: >"$grabprobe_log"
"$grabprobe" hold 1500 >"$grabprobe_log" 2>&1 &
grabprobe_pid=$!

# Start the locker only once grabprobe reports both grabs are held, so the
# contention is deterministic: the locker starts against an already-held
# root regardless of how slowly the machine or the processes start.
wait_for_line "$grabprobe_log" "hold grab_pointer: SUCCESS" 10 ||
	fail "grabprobe did not take the grabs in the contention phase"

# Start the locker; it retries the grabs while grabprobe holds them.
"$alock" -bg blank -cursor blank -auth test:password=secret >"$alock_log" 2>&1 &
alock_pid=$!

# Input injected during the hold must not reach the sentinel.
sleep 0.3
"$xdrive" type evil
"$xdrive" click 100 100

# Wait for grabprobe to release the grabs (it holds them for 1500 ms).
wait "$grabprobe_pid" || fail "grabprobe hold failed during the contention phase"
grabprobe_pid=""

# Immediately after the release the locker takes the grabs; input must
# still not leak. Give it a moment to acquire them and enter its loop.
sleep 0.3
"$xdrive" type evil
"$xdrive" click 100 100

# The locker must now be running (locked).
if ! kill -0 "$alock_pid" 2>/dev/null; then
	fail "the locker exited during the contention phase"
fi

# Drop anything the contention phase typed so the wrong-password check
# below starts from an empty password field.
"$xdrive" key ff1b

# --- 3. wrong password ----------------------------------------------------

echo "check-lock-xvfb: wrong password (must stay locked)"
"$xdrive" type wrong
"$xdrive" key ff0d
sleep 0.5
if ! kill -0 "$alock_pid" 2>/dev/null; then
	fail "a wrong password unlocked the locker"
fi
# After a failed attempt the locker discards input until the auth helper's
# error arrives (~0.6-0.8 s after Return) plus DENIED_MS (2.5 s), i.e. until
# ~3.3 s after Return. Wait well past that so the correct password below is
# not thrown away even on a loaded runner.
sleep 5

# --- 4. unlock ------------------------------------------------------------

echo "check-lock-xvfb: correct password (must exit 0)"
"$xdrive" type secret
"$xdrive" key ff0d
wait_exit "$alock_pid" 10
alock_rc=$WAIT_EXIT_RC
alock_pid=""
if [ "$alock_rc" -ne 0 ]; then
	fail "the locker did not exit 0 after the correct password (rc=$alock_rc)"
fi

# No injected input may have reached the sentinel during the
# lock/contention/unlock run.
if [ -s "$sentinel_log" ]; then
	fail "the sentinel received input while the locker held its grabs"
fi

# --- 5. timeout: the grabs cannot be acquired within the budget -----------

echo "check-lock-xvfb: timeout (grabprobe hold 60000, must fail closed)"

# The competing client holds root for 60 s, far longer than the locker's
# ~10 s retry budget, so the locker must give up and fail closed. The hold
# must outlast the whole retry loop even on a slow machine: the loop's wall
# time grows with machine speed, while the hold stays fixed at 60 s.
: >"$grabprobe_log"
"$grabprobe" hold 60000 >"$grabprobe_log" 2>&1 &
grabprobe_pid=$!

# Start the locker only once grabprobe reports both grabs are held, so it
# can never acquire them.
wait_for_line "$grabprobe_log" "hold grab_pointer: SUCCESS" 10 ||
	fail "grabprobe did not take the grabs in the timeout phase"

"$alock" -bg blank -cursor blank -auth test:password=secret >"$timeout_log" 2>&1 &
alock_pid=$!

# The locker gives up after its ~10 s budget; wait for it (bounded at 30 s).
wait_exit "$alock_pid" 30
alock_rc=$WAIT_EXIT_RC
alock_pid=""
if [ "$alock_rc" -eq 0 ]; then
	fail "the locker exited 0 although it could not grab"
fi
if [ "$alock_rc" -eq -1 ]; then
	fail "the locker did not exit within 30 s in the timeout case"
fi
if ! grep -q "could not grab" "$timeout_log"; then
	fail "the locker's stderr in the timeout case lacks 'could not grab'"
fi

# The locker has already failed; stop the competing grabber and reap it.
kill "$grabprobe_pid" 2>/dev/null || true
wait "$grabprobe_pid" 2>/dev/null || true
grabprobe_pid=""

echo "check-lock-xvfb: PASS"
