#!/bin/sh
# cargo_test.sh SECONDS ARGUMENTS...: cargo test ARGUMENTS, stopped after SECONDS. BuildKit repeats
# the last lines of a step that failed: they are the tests that failed and what they said. A test
# that says it skipped itself fails too: what a step cannot have is left out by name.
# The test programs run beside each other, BESIDE of them at a time (one if not set): cargo itself
# runs one after the other, and most of a test's time is waiting. cargo starts later.sh in place of
# each, which writes down how; then they run, and each one's lines are said together.
# It compiles niced, for the build beside it, and tests at its own priority: some tests measure time,
# and a niced one gets no processor beside a busy step.
set -eu
limit=$1; shift
log=$(mktemp)
uptime() { cut -d. -f1 /proc/uptime; }
start=$(uptime)
here=$(cd "$(dirname "$0")" && pwd)
later=$(mktemp -d)
beside() {
    find "$later" -name '*.run' | sort | sed 's/\.run$//' |
        timeout -k 10 "$limit" xargs -P "${BESIDE:-1}" -I '{}' sh -c '
            cd "$(cat "$1.dir")" && xargs -0 -x -n 9999 env -i < "$1.run" > "$1.log" 2>&1
            echo $? > "$1.rc"; [ "$(cat "$1.rc")" -eq 0 ]' sh '{}'
    ended=$?
    for run in "$later"/*.run; do
        [ -e "$run" ] || continue
        run=${run%.run}
        echo "     Ran $(cat "$run.name")"
        cat "$run.log" 2>/dev/null || :
        code=$(cat "$run.rc" 2>/dev/null) || code=never
        [ "$code" = 0 ] || echo "test program ended with $code: $(cat "$run.name")"
    done
    # xargs says 123 when a program failed; cargo says 101.
    case $ended in 0) ;; 123) return 101 ;; *) return "$ended" ;; esac
}
{ nice -n 10 timeout -k 10 "$limit" cargo test --no-run "$@" 2>&1 &&
    timeout -k 10 "$limit" cargo test \
        --config "target.'cfg(all())'.runner=['sh','$here/later.sh','$later']" "$@" 2>&1 &&
    beside 2>&1 && echo 0 > "$log.rc" || echo $? > "$log.rc"; } | tee "$log"
result=$(cat "$log.rc")
took=$(($(uptime) - start))
skipped=$(grep ' SKIPPED, ' "$log" || :)
named=$(grep -cE '^ +Running .*\(.*\)$' "$log" || :)
kept=$(find "$later" -name '*.rc' | wc -l | tr -d ' ')
if [ "$result" -eq 0 ] && [ "$named" -ne "$kept" ]; then
    echo "cargo named $named test programs, $kept were run"
    result=1
fi
rm -r "$later"
if [ "$result" -eq 0 ] && [ -z "$skipped" ]; then rm "$log" "$log.rc"; exit 0; fi
if [ "$result" -ne 0 ]; then
    echo "cargo test failed ($result):"
    grep -E '^test .* FAILED$|^test program ended with ' "$log" | sort -u | head -n 40 || :
    grep -E -A1 '^thread .* panicked at |^error(\[|: could not compile)' "$log" |
        grep -v '^--$' | head -n 40 || :
fi
# The build's stages have coreutils' timeout: 124, or 137 when the program had to be killed. The
# locked environment, where this script's own tests also run, has busybox's: 143. The last two are any
# SIGKILL's or SIGTERM's, so the time decides.
case $result in 124|137|143)
    [ "$took" -lt "$limit" ] || echo "stopped after $limit seconds: a test hangs" ;;
esac
[ -z "$skipped" ] || printf 'tests that did not run, not left out by name:\n%s\n' "$skipped"
rm "$log" "$log.rc"
exit 1
