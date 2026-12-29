#!/bin/sh
# check_jobs.sh platform-test|reborn-test: how many jobs this check may run: together five of the
# twelve jobs.sh counts, the build beside them has the rest. With ALONE set nothing runs beside a check.
set -eu
all=$(nproc)
[ "$all" -le "${JOBS:-12}" ] || all=${JOBS:-12}
part=$((all * 5 / 12))
# The platform's check takes longer than Reborn's.
reborn=$((part * 2 / 5))
[ "$reborn" -ge 1 ] || reborn=1
case $1 in
    platform-test) n=$((part - reborn)) ;;
    reborn-test) n=$reborn ;;
    *) echo "check_jobs.sh: unknown check $1" >&2; exit 2 ;;
esac
[ -z "${ALONE:-}" ] || n=$all
[ "$n" -ge 1 ] || n=1
echo "$n"
