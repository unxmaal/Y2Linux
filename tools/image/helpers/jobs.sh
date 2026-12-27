#!/bin/sh
# jobs.sh kernel|small|platform|reborn|root: how many jobs this stage may run. Twelve in all, fewer
# with fewer processors (nproc) or with build.py --jobs N (JOBS). The kernel and the root's step run
# alone; small, platform and reborn run side by side and share. The root's step runs make -j2, and
# its number is each package's. The number changes no byte of what is built.
set -eu
all=$(nproc)
[ "$all" -le "${JOBS:-12}" ] || all=${JOBS:-12}
# The platform is one large crate: more than two jobs do not shorten it.
platform=1
[ "$all" -lt 6 ] || platform=2
case $1 in
    kernel) n=$all ;;
    small) n=1 ;;
    platform) n=$platform ;;
    reborn) n=$((all - platform - 1)) ;;
    root) n=$((all / 2)) ;;
    *) echo "jobs.sh: unknown stage $1" >&2; exit 2 ;;
esac
[ "$n" -ge 1 ] || n=1
echo "$n"
