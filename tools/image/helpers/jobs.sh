#!/bin/sh
# jobs.sh kernel|small|platform|reborn|root|platform-test|reborn-test: how many jobs this step may
# run. Twelve in all, fewer with fewer processors (nproc) or with build.py --jobs N (JOBS, 5 at
# least). The kernel's step runs alone. The two long checks run beside everything after it and have
# half: the build's longest chain is y2-platform, a crate more than two jobs do not shorten, then
# the root, which compiles nothing. small, platform and reborn share the other half; then the root's
# step has it, which runs make -j2: its number is each package's. ALONE: a check in a docker where
# nothing runs beside it. The number changes no byte of what is built.
set -eu
all=$(nproc)
[ "$all" -le "${JOBS:-12}" ] || all=${JOBS:-12}
checks=$((all / 2))
build=$((all - checks))
# The platform's check takes longer than Reborn's.
reborn_test=$((checks / 3))
[ "$reborn_test" -ge 1 ] || reborn_test=1
platform=1
[ "$build" -lt 5 ] || platform=2
case $1 in
    kernel) n=$all ;;
    small) n=1 ;;
    platform) n=$platform ;;
    reborn) n=$((build - platform - 1)) ;;
    root) n=$((build / 2)) ;;
    platform-test) n=$((checks - reborn_test)); [ -z "${ALONE:-}" ] || n=$all ;;
    reborn-test) n=$reborn_test; [ -z "${ALONE:-}" ] || n=$all ;;
    *) echo "jobs.sh: unknown stage $1" >&2; exit 2 ;;
esac
[ "$n" -ge 1 ] || n=1
echo "$n"
