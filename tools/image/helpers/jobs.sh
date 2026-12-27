#!/bin/sh
# jobs.sh small|platform|reborn|root: how many jobs this step of the build may run. Twelve in all,
# fewer with fewer processors (nproc) or with build.py --jobs N (JOBS). The two long checks run
# beside these steps and have the other half (check_jobs.sh, a file of its own: a change of it builds
# nothing of ours again; the kernel, which runs alone, counts for itself for the same reason).
# The longest chain is y2-platform, a crate more than two jobs do not shorten, then the root, which
# compiles nothing. small, platform and reborn run side by side and share; then the root's step has
# their half: it runs make -j2, and its number is each package's. The number changes no byte of what
# is built.
set -eu
all=$(nproc)
[ "$all" -le "${JOBS:-12}" ] || all=${JOBS:-12}
half=$((all - all / 2))
platform=1
[ "$half" -lt 5 ] || platform=2
case $1 in
    small) n=1 ;;
    platform) n=$platform ;;
    reborn) n=$((half - platform - 1)) ;;
    root) n=$((half / 2)) ;;
    *) echo "jobs.sh: unknown stage $1" >&2; exit 2 ;;
esac
[ "$n" -ge 1 ] || n=1
echo "$n"
