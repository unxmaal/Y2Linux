#!/bin/sh
# cargo_test.sh SECONDS ARGUMENTS...: cargo test ARGUMENTS, stopped after SECONDS. BuildKit repeats
# the last lines of a step that failed: they are the tests that failed and what they said. A test
# that says it skipped itself fails too: what a step cannot have is left out by name.
set -eu
limit=$1; shift
log=$(mktemp)
{ timeout -k 10 "$limit" cargo test "$@" 2>&1 && echo 0 > "$log.rc" || echo $? > "$log.rc"; } | tee "$log"
result=$(cat "$log.rc")
skipped=$(grep ' SKIPPED, ' "$log" || :)
if [ "$result" -eq 0 ] && [ -z "$skipped" ]; then rm "$log" "$log.rc"; exit 0; fi
if [ "$result" -ne 0 ]; then
    echo "cargo test failed ($result):"
    grep -E '^test .* FAILED$' "$log" | sort -u | head -n 40 || :
    grep -E -A1 '^thread .* panicked at |^error(\[|: could not compile)' "$log" |
        grep -v '^--$' | head -n 40 || :
fi
# timeout's own statuses: 124, or 137 when the program had to be killed.
case $result in 124|137) echo "stopped after $limit seconds: a test hangs";; esac
[ -z "$skipped" ] || printf 'tests that did not run, not left out by name:\n%s\n' "$skipped"
rm "$log" "$log.rc"
exit 1
