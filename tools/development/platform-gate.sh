#!/bin/sh
# Every check a platform commit needs, in one run; prints "GATE OK" only when all pass:
# cargo fmt, clippy (no warning), the armv7 type check, the code-quality ratchet over the platform and
# Y2Reborn (tools/development/code-quality.py), cargo test (no failure) and the byte comparison of
# every golden case's stdout and files against a baseline (tools/development/platform-raw-goldens.py).
#
#   tools/development/platform-gate.sh                         # gate a change (semantic, the default)
#   tools/development/platform-gate.sh <baseline dir>          # gate a change byte for byte (critical code)
#   tools/development/platform-gate.sh --baseline <new dir>    # record the byte baseline from the current tree
#
# The default (PLATFORM-RUST-IDIOMATIC-PLAN.md §2): the golden suite (parsed JSON; text exactly; it
# says how many recorded cases were compared and fails when one was not), the /data
# record compatibility check against the last release (tools/development/record-compat.py) and Reborn's
# contract test (tools/development/reborn-contract.py, then `cargo test` in ../Y2Reborn) replace the byte
# comparison. A deliberate output change re-records its goldens (Y2_RECORD_GOLDENS=1) and is reviewed with
# tools/development/golden-diff.py before the commit.
#
# Record the baseline once from the commit you start from (outputs of HEAD), then gate every change against
# it. A deliberate change of recorded calls or files (re-recorded with Y2_RECORD_GOLDENS=1) moves the
# baseline for exactly those cases: copy them from <baseline>.now/ into the baseline and note why.
# SPDX-License-Identifier: GPL-2.0-only
set -u
cd "$(dirname "$0")/../.." || exit 1
project=$PWD
if [ "${1:-}" = "--baseline" ]; then
    [ -n "${2:-}" ] && [ ! -e "$2" ] || { echo "usage: $0 --baseline <new directory>" >&2; exit 2; }
    (cd platform && cargo build --offline --locked -q) || exit 1
    # The suites run with raw outputs kept: their own shape assertions fail by design (stderr).
    python3 tools/development/platform-raw-goldens.py platform/target/debug/y2-platform "$2" >/dev/null 2>&1 || exit 1
    echo "baseline recorded in $2 from $(git rev-parse --short HEAD)"
    exit 0
fi
baseline=${1:-}
[ -z "$baseline" ] || [ -d "$baseline" ] || { echo "no baseline at $baseline" >&2; exit 2; }
# Cargo never deletes the output of an earlier version, flag set or test binary: Y2Reborn's target/debug had
# reached 197 GB (2026-11-28). Past Y2_TARGET_LIMIT_GB (default 20) a host build folder starts over.
limit_gb=${Y2_TARGET_LIMIT_GB:-20}
for debug in "$project/platform/target/debug" "$project/../Y2Reborn/target/debug"; do
    [ -d "$debug" ] || continue
    size_gb=$(( $(du -sk "$debug" | cut -f1) / 1048576 ))
    if [ "$size_gb" -ge "$limit_gb" ]; then
        echo "note: $debug is $size_gb GB (limit $limit_gb GB): removed, this run rebuilds it"
        rm -rf "$debug"
    fi
done
# Judged by exit status; the text is only looked at for warnings, so it must have no colour (CI asks for it).
export CARGO_TERM_COLOR=never
fail() { printf '%s\n' "$log" | tail -40; echo "GATE FAIL $1"; exit 1; }
stage() {
    name=$1; shift
    log=$("$@" 2>&1) || fail "$name (exit $?)"
}
no_warning() { ! printf '%s\n' "$log" | grep -qE '^(warning|error)' || fail "$1"; }
armv7() { PKG_CONFIG_ALLOW_CROSS=1 cargo check --offline --locked -q --target armv7-unknown-linux-gnueabihf; }
goldens() {
    # Without a user namespace the power conversation cannot run: left out by name, and named as skipped.
    without=
    unshare -r true 2>/dev/null || without='--without power/power-conversation'
    # shellcheck disable=SC2086  # two words or none
    Y2_PLATFORM_RUST="$project/platform/target/debug/y2-platform" PYTHONPATH=.:tests \
        python3 tests/platform_recorded.py $without || return
    PYTHONPATH=.:tests python3 -m unittest -v tests.test_runner_inventory tests.test_platform_gate
}
contract() { (cd "$reborn" && cargo test --offline -q -p reborn-platform reborn_reads_the_platform); }
cd platform || exit 1
stage fmt cargo fmt
stage clippy cargo clippy --offline --locked --all-targets -q
no_warning clippy
# A type check links nothing: libdbus-sys (y2-radiod) only needs pkg-config to answer for the target.
stage armv7 armv7
no_warning armv7
stage 'code quality: docs/CODING-STANDARD.md, an improvement is recorded with --update' \
    python3 "$project/tools/development/code-quality.py"
stage couplings python3 "$project/tools/development/reborn-couplings.py"
stage tests cargo test --offline --locked -q
stage build cargo build --offline --locked -q
if [ -z "$baseline" ]; then
    cd "$project" || exit 1
    stage goldens goldens
    printf '%s\n' "$log" | tail -1 | grep -q '^OK' || fail goldens
    printf '%s\n' "$log" | grep '^[0-9]* of [0-9]* recorded cases compared' || fail goldens
    # Y2_ALL_TESTS=1 (CI): a test that did not run is a failure.
    if printf '%s\n' "$log" | grep -q '^OK (.*skipped'; then
        printf '%s\n' "$log" | grep '\.\.\. skipped'
        [ "${Y2_ALL_TESTS:-}" != 1 ] || fail 'goldens: skipped'
    fi
    stage '/data records' python3 tools/development/record-compat.py
    reborn="$project/../Y2Reborn"
    log="no Y2Reborn at $reborn"
    [ -d "$reborn" ] || fail 'Reborn contract'
    stage 'Reborn contract' python3 tools/development/reborn-contract.py "$reborn"
    stage 'Reborn contract' contract
    printf '%s\n' "$log" | grep -q 'test result: ok. 1 passed' || fail 'Reborn contract: did not run'
    echo "GATE OK"
    exit 0
fi
cd "$project/platform" || exit 1
now="$baseline.now"
rm -rf "$now"
python3 "$project/tools/development/platform-raw-goldens.py" target/debug/y2-platform "$now" >/dev/null 2>&1 || {
    echo "GATE FAIL raw goldens did not run"
    exit 1
}
differences=$(diff -rq "$baseline" "$now")
same=$?
if [ "$same" -ne 0 ]; then
    echo "$differences" | head -20
    echo "GATE FAIL raw ($(echo "$differences" | wc -l) cases differ from the baseline)"
    exit 1
fi
echo "GATE OK"
